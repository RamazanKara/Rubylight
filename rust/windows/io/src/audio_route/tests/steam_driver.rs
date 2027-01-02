//! Unit tests for Steam Streaming Speakers INF installation, warm-up, and default restoration.

use super::*;
use std::sync::{MutexGuard, PoisonError};

// Each install releases STEAM_INSTALL while running callbacks. Keep the
// entire setup, exercise and assertions of each shared-state test together
// without holding that production lock across a callback.
struct InstallFixture {
    _serial: MutexGuard<'static, ()>,
    previous: Option<SteamInstall>,
}

fn install_fixture() -> InstallFixture {
    static SERIAL: Mutex<()> = Mutex::new(());
    let serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    InstallFixture {
        _serial: serial,
        previous: STEAM_INSTALL.lock().unwrap().take(),
    }
}

impl Drop for InstallFixture {
    fn drop(&mut self) {
        *STEAM_INSTALL.lock().unwrap_or_else(PoisonError::into_inner) = self.previous.take();
    }
}

fn driver(len: u64) -> SteamInf {
    SteamInf {
        len,
        modified: None,
    }
}

/// The console, multimedia and communications defaults; an empty name is none.
fn roles(ids: [&str; 3]) -> [Option<String>; 3] {
    ids.map(|id| (!id.is_empty()).then(|| id.to_owned()))
}

/// Runs a route with no endpoint listed, whose install `succeeds` or not and never
/// brings one. Returns how often it installed and whether the route says it did.
fn install(
    directory: &Path,
    driver: &SteamInf,
    before: &[Option<String>; 3],
    succeeds: bool,
) -> Result<(u32, bool)> {
    let mut installs = 0;
    let (_, installed) = steam_speakers_with(
        directory,
        Some(driver),
        |_| Ok(before.clone()),
        Vec::new(),
        |_| {
            installs += 1;
            succeeds
        },
        || Ok(Vec::new()),
        Duration::ZERO,
        || {},
    )?;
    Ok((installs, installed))
}

/// Runs a route that must neither install, for the reason `why`, nor wait for an endpoint.
fn no_install(
    directory: &Path,
    driver: Option<&SteamInf>,
    before: &[Option<String>; 3],
    available: Vec<Endpoint>,
    wait: Duration,
    why: &str,
) -> Result<()> {
    let (_, installed) = steam_speakers_with(
        directory,
        driver,
        |_| Ok(before.clone()),
        available,
        |_| panic!("{why}"),
        || unreachable!("nor wait for an endpoint"),
        wait,
        || unreachable!("no driver was installed"),
    )?;
    assert!(!installed, "{why}");
    Ok(())
}

/// Makes the disabled `sink` visible again, with nothing pending and Windows listing it at once.
fn reenable(
    directory: &Path,
    sink: &Endpoint,
    before: &[Option<String>; 3],
    headless: bool,
) -> Result<Vec<Endpoint>> {
    try_reenable_disabled_virtual_sink_with(
        directory,
        sink,
        None,
        before,
        Default::default(),
        headless,
        |_| Ok(()),
        |_, _| Ok(()),
        || Ok(vec![sink.clone()]),
        Duration::from_millis(50),
    )
    .map_err(|e| e.error)
}

/// A PC whose defaults and active playback endpoints the test sets.
struct HeadlessBackend {
    playback: Mutex<[Option<String>; 3]>,
    active_playback: Mutex<std::result::Result<Vec<Endpoint>, String>>,
    visibility_calls: Mutex<Vec<(String, bool)>>,
}

impl HeadlessBackend {
    /// `sink` is the default for every role and the only active endpoint.
    fn with_only(sink: &Endpoint) -> Self {
        Self {
            playback: Mutex::new(roles([&sink.id; 3])),
            active_playback: Mutex::new(Ok(vec![sink.clone()])),
            visibility_calls: Mutex::new(Vec::new()),
        }
    }
}

impl RestoreBackend for HeadlessBackend {
    fn defaults_for(&self, flow: EDataFlow) -> Result<[Option<String>; 3]> {
        Ok(if flow == eRender {
            self.playback.lock().unwrap().clone()
        } else {
            Default::default()
        })
    }
    fn set_default(&self, id: &str, role: ERole) -> Result<()> {
        let index = ROLES.iter().position(|r| *r == role).unwrap();
        self.playback.lock().unwrap()[index] = Some(id.to_owned());
        Ok(())
    }
    fn format(&self, _id: &str) -> Result<Vec<u8>> {
        Ok(Vec::new())
    }
    fn set_format(&self, _id: &str, _format: &[u8]) -> Result<()> {
        Ok(())
    }
    fn set_visibility(&self, id: &str, visible: bool) -> Result<()> {
        self.visibility_calls
            .lock()
            .unwrap()
            .push((id.to_owned(), visible));
        Ok(())
    }
    fn active_playback_endpoints(&self) -> Result<Vec<Endpoint>> {
        self.active_playback
            .lock()
            .unwrap()
            .clone()
            .map_err(|msg| anyhow::anyhow!(msg))
    }
}

#[test]
fn a_futile_install_is_not_repeated_for_the_same_driver_only() {
    let profile = Path::new("C:/profile");
    let driver = driver(1);
    let newer = SteamInf {
        len: 2,
        modified: None,
    };
    assert!(steam_install_due(None, profile, Some(&driver)));
    let futile = SteamInstall::Futile {
        directory: profile.into(),
        inf: Some(driver.clone()),
    };
    assert!(!steam_install_due(Some(&futile), profile, Some(&driver)));
    // Another profile, a newer driver, or a driver that appeared since: installed.
    assert!(steam_install_due(
        Some(&futile),
        Path::new("C:/other"),
        Some(&driver)
    ));
    assert!(steam_install_due(Some(&futile), profile, Some(&newer)));
    assert!(steam_install_due(Some(&futile), profile, None));
    // An install already running is never started beside.
    let running = SteamInstall::Installing {
        directory: profile.into(),
        before: [None, None, None],
        inf: Some(driver.clone()),
    };
    assert!(!steam_install_due(Some(&running), profile, Some(&driver)));
}

#[test]
fn a_futile_install_runs_again_after_its_endpoint_appears() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let _fixture = install_fixture();
    let before = [None, None, None];
    let driver = driver(1);
    assert_eq!(
        install(directory.path(), &driver, &before, true)?,
        (1, true)
    );
    assert!(matches!(
        STEAM_INSTALL.lock().unwrap().as_ref(),
        Some(SteamInstall::Futile { .. })
    ));
    // No endpoint for the same driver: not installed again.
    no_install(
        directory.path(),
        Some(&driver),
        &before,
        Vec::new(),
        Duration::ZERO,
        "a futile install must not run again",
    )?;
    // Windows lists the endpoint: the futile record is dropped.
    no_install(
        directory.path(),
        Some(&driver),
        &before,
        vec![steam_endpoint("{steam}")],
        Duration::ZERO,
        "a listed endpoint needs no install",
    )?;
    assert!(STEAM_INSTALL.lock().unwrap().is_none());
    // Gone again: the driver is installed for again.
    assert_eq!(
        install(directory.path(), &driver, &before, false)?,
        (1, false)
    );
    Ok(())
}

#[test]
fn a_newer_steam_driver_is_installed_again() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let _fixture = install_fixture();
    let driver = driver(1);
    let newer = SteamInf {
        len: 2,
        modified: Some(std::time::SystemTime::UNIX_EPOCH),
    };
    *STEAM_INSTALL.lock().unwrap() = Some(SteamInstall::Futile {
        directory: directory.path().into(),
        inf: Some(driver.clone()),
    });
    assert_eq!(
        install(directory.path(), &newer, &[None, None, None], false)?,
        (1, false)
    );
    Ok(())
}

#[test]
fn a_launch_does_not_wait_for_a_running_install() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let _fixture = install_fixture();
    *STEAM_INSTALL.lock().unwrap() = Some(SteamInstall::Installing {
        directory: directory.path().into(),
        before: roles(["speakers", "speakers", ""]),
        inf: None,
    });
    let began = std::time::Instant::now();
    no_install(
        directory.path(),
        None,
        &[None, None, None],
        Vec::new(),
        STEAM_ENDPOINT_WAIT,
        "a launch must not install beside a running install",
    )?;
    assert!(
        began.elapsed() < Duration::from_secs(1),
        "the launch waited"
    );
    // The running install is left alone.
    assert!(matches!(
        STEAM_INSTALL.lock().unwrap().as_ref(),
        Some(SteamInstall::Installing { .. })
    ));
    Ok(())
}

#[test]
fn an_install_that_could_not_put_the_defaults_back_is_retried_by_the_next_route() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let _fixture = install_fixture();
    let users = roles(["{physical}", "{physical}", ""]);
    let driver = driver(1);
    // The restore cannot put the moved defaults back now.
    assert_eq!(install(directory.path(), &driver, &users, true)?, (1, true));
    let all = [steam_endpoint("{steam}")];
    let moved = roles(["{steam}", "{steam}", ""]);
    let saved = pending(directory.path()).context("the install is recoverable")?;
    assert_eq!(snapshot_defaults(moved, Some(&saved), &all, None), users);
    no_install(
        directory.path(),
        Some(&driver),
        &[None, None, None],
        Vec::new(),
        Duration::ZERO,
        "the driver found no endpoint; it is not installed again",
    )?;
    assert!(matches!(
        STEAM_INSTALL.lock().unwrap().as_ref(),
        Some(SteamInstall::Futile { .. })
    ));
    Ok(())
}

fn steam_stream(dir: &Path) -> Active {
    Active {
        directory: dir.into(),
        sink: "steam".into(),
        virtual_sink: true,
        host_audio: false,
        requested_sink: String::new(),
        owns_journal: true,
        users: 1,
        channels: BTreeMap::new(),
    }
}

#[test]
fn setup_switch_records_the_defaults_before_windows_moves_them_and_recovers_after_a_crash()
-> Result<()> {
    let _fixture = install_fixture();
    let users = roles(["pc", "pc", "headset"]);
    let all = [
        steam_endpoint("steam"),
        user_sink_endpoint("pc"),
        user_sink_endpoint("headset"),
    ];
    for crash in [false, true] {
        let dir = tempfile::tempdir()?;
        let audio = FakeRestoreBackend {
            outputs: None,
            playback: Mutex::new(users.clone()),
            capture: Default::default(),
            unplugged: Default::default(),
        };
        let switched = std::panic::catch_unwind(|| {
            switch_on_with(
                dir.path(),
                &all[0],
                &all[1..],
                |_| {
                    assert!(PLAYBACK_SETUP.try_lock().is_err());
                    assert!(ACTIVE.try_lock().is_err());
                    audio.defaults_for(eRender)
                },
                |id, visible| {
                    assert!(visible);
                    assert_eq!(id, "steam");
                    let saved = pending(dir.path()).expect("write before making visible");
                    assert_eq!(saved.before, users);
                    assert!(saved.install_until.is_some());
                    *audio.playback.lock().unwrap() = roles(["steam"; 3]);
                    Ok(())
                },
                || {
                    if crash {
                        panic!("host lost just after the switch");
                    }
                    Ok(all.to_vec())
                },
                Duration::ZERO,
                |dir| restore_with(dir, &all, false, &audio),
            )
        });
        if crash {
            assert!(switched.is_err());
            assert_eq!(audio.defaults_for(eRender)?, roles(["steam"; 3]));
        } else {
            switched.unwrap()?;
            assert_eq!(audio.defaults_for(eRender)?, users);
        }
        assert!(STEAM_INSTALL.lock().unwrap().is_none());
        // After the process exits only the file can identify the old outputs.
        let mut saved = pending(dir.path()).context("watch for late promotion")?;
        saved.install_until = Some(std::time::UNIX_EPOCH);
        save(dir.path(), &saved)?;
        restore_with(dir.path(), &all, false, &audio)?;
        assert_eq!(audio.defaults_for(eRender)?, users);
        assert!(!has_pending_playback(dir.path()));
    }
    Ok(())
}

#[test]
fn setup_switch_leaves_a_stream_that_started_during_enumeration_in_charge() -> Result<()> {
    let _fixture = install_fixture();
    let users = roles(["pc", "pc", "headset"]);
    let all = [
        steam_endpoint("steam"),
        user_sink_endpoint("pc"),
        user_sink_endpoint("headset"),
    ];
    for appears in [true, false] {
        let dir = tempfile::tempdir()?;
        let result = switch_on_with(
            dir.path(),
            &all[0],
            &all[1..],
            |_| Ok(users.clone()),
            |_, visible| {
                assert!(visible, "must not roll back under a stream");
                Ok(())
            },
            || {
                let _setup = PLAYBACK_SETUP.try_lock().unwrap();
                let mut active = ACTIVE.try_lock().unwrap();
                let record = pending(dir.path()).unwrap();
                assert_eq!(
                    snapshot_defaults(
                        roles(["steam"; 3]),
                        Some(&record),
                        &all,
                        STEAM_INSTALL.lock().unwrap().as_ref()
                    ),
                    users
                );
                *active = Some(steam_stream(dir.path()));
                Ok(if appears { all.to_vec() } else { vec![] })
            },
            Duration::ZERO,
            |_| unreachable!("the stream has the sound"),
        );
        let blocked = switch_on_with(
            dir.path(),
            &all[0],
            &all[1..],
            |_| unreachable!("no snapshot while a stream has the sound"),
            |_, _| unreachable!(),
            || unreachable!(),
            Duration::ZERO,
            |_| unreachable!(),
        );
        let stream = ACTIVE.lock().unwrap().take();
        assert!(stream.is_some());
        assert_eq!(result.is_ok(), appears);
        assert!(blocked.is_err());
        assert_eq!(pending(dir.path()).unwrap().before, users);
        assert!(STEAM_INSTALL.lock().unwrap().is_none());
    }
    Ok(())
}

#[test]
fn setup_switch_rolls_back_a_missing_endpoint_but_keeps_watching_the_defaults() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let _fixture = install_fixture();
    let mut visibility = Vec::new();
    let mut replayed = false;
    let switched = switch_on_with(
        dir.path(),
        &steam_endpoint("steam"),
        &[],
        |_| Ok(roles(["pc"; 3])),
        |_, visible| {
            visibility.push(visible);
            Ok(())
        },
        || Ok(vec![]),
        Duration::ZERO,
        |_| {
            replayed = true;
            Ok(())
        },
    );
    assert!(switched.is_err());
    assert_eq!(visibility, [true, false]);
    assert!(replayed);
    assert!(has_pending_playback(dir.path()));
    assert!(STEAM_INSTALL.lock().unwrap().is_none());
    Ok(())
}

#[test]
fn the_warm_up_skips_routes_that_never_install_speakers() -> Result<()> {
    // The default route streams system audio without playing it on the PC.
    assert!(wants_virtual_speakers(&Config::parse("")?));
    for off in [
        "play_audio_on_pc = true\n",
        "stream_audio = false\n",
        "audio_capture_mode = game\n",
        "audio_sink_capture_only = true\naudio_sink = HDMI TV\n",
    ] {
        assert!(!wants_virtual_speakers(&Config::parse(off)?), "{off}");
    }
    Ok(())
}

#[test]
fn an_install_that_moves_the_defaults_puts_the_users_back() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let users = roles(["speakers", "speakers", "headset"]);
    let all = [
        steam_endpoint("steam"),
        user_sink_endpoint("speakers"),
        user_sink_endpoint("headset"),
    ];
    for (current, switches, refuses) in [
        (roles(["steam", "steam", "headset"]), true, false),
        (users.clone(), false, false),
        (roles(["TV", "TV", "headset"]), false, false),
        (roles(["steam", "steam", "headset"]), true, true),
    ] {
        save(
            dir.path(),
            &Journal {
                before: users.clone(),
                install_until: Some(std::time::UNIX_EPOCH),
                ..Default::default()
            },
        )?;
        let audio = FakeRestoreBackend {
            outputs: None,
            playback: Mutex::new(current.clone()),
            capture: Default::default(),
            unplugged: Mutex::new(if refuses {
                vec!["speakers".into()]
            } else {
                vec![]
            }),
        };
        let (result, attempted) = restore_with_logging_lock_report(
            &Mutex::new(()),
            dir.path(),
            &all,
            false,
            &audio,
            false,
        );
        assert_eq!(attempted, switches);
        assert_eq!(result.is_err(), refuses);
        assert_eq!(
            audio.defaults_for(eRender)?,
            if switches && !refuses {
                users.clone()
            } else {
                current
            }
        );
    }
    Ok(())
}

#[test]
fn a_snapshot_taken_during_an_install_keeps_the_users_defaults() {
    let users = roles(["{physical}", "{physical}", ""]);
    let moved = roles(["{steam}", "{steam}", ""]);
    let running = SteamInstall::Installing {
        directory: "C:/profile".into(),
        before: users.clone(),
        inf: None,
    };
    let all = [steam_endpoint("{steam}")];
    // An install moved the console and multimedia roles to its endpoint before
    // putting the user's back: the stream must journal the user's device.
    assert_eq!(
        snapshot_defaults(moved.clone(), None, &all, Some(&running)),
        users
    );
    // Without the running install's snapshot the moved endpoint is host-owned and
    // the user's speaker would not be put back at all (issue: lost defaults).
    assert_eq!(
        snapshot_defaults(moved, None, &all, None),
        [None, None, None]
    );
}

#[test]
fn refresh_error_after_install_restores_or_preserves_unrestored_defaults() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let _fixture = install_fixture();
    let users = roles(["{physical}", "{physical}", ""]);
    let driver = driver(3);

    let mut restored_calls = 0;
    let err = steam_speakers_with(
        directory.path(),
        Some(&driver),
        |_| Ok(users.clone()),
        Vec::new(),
        |_| true,
        || bail!("endpoint enumeration failed"),
        Duration::ZERO,
        || {
            restored_calls += 1;
            assert_eq!(pending(directory.path()).unwrap().before, users);
        },
    )
    .unwrap_err();
    assert!(err.to_string().contains("endpoint enumeration failed"));
    assert_eq!(restored_calls, 1);
    assert!(STEAM_INSTALL.lock().unwrap().is_none());
    assert_eq!(pending(directory.path()).unwrap().before, users);
    Ok(())
}

#[test]
fn concurrent_unrestored_retry_does_not_clobber_active_installing_state() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let _fixture = install_fixture();
    let concurrent = SteamInstall::Installing {
        directory: dir.path().into(),
        before: roles(["{other}", "", ""]),
        inf: Some(driver(4)),
    };
    *STEAM_INSTALL.lock().unwrap() = Some(concurrent.clone());
    save(
        dir.path(),
        &Journal {
            before: roles(["{physical}", "", ""]),
            install_until: Some(std::time::UNIX_EPOCH),
            ..Default::default()
        },
    )?;
    let audio = FakeRestoreBackend {
        outputs: None,
        playback: Mutex::new(roles(["{physical}", "", ""])),
        capture: Default::default(),
        unplugged: Default::default(),
    };
    assert!(
        restore_with(
            dir.path(),
            &[user_sink_endpoint("{physical}")],
            false,
            &audio
        )
        .is_err()
    );
    assert!(has_pending_playback(dir.path()));
    assert_eq!(
        pending(dir.path()).unwrap().before,
        roles(["{physical}", "", ""])
    );
    assert_eq!(*STEAM_INSTALL.lock().unwrap(), Some(concurrent));
    Ok(())
}

#[test]
fn recovery_skips_when_stream_is_active_and_runs_when_idle() {
    let idle: Mutex<Option<Active>> = Mutex::new(None);
    let setup = Mutex::new(());
    let dir = Path::new("unused");
    let mut ran = false;
    recover_inner_with(&setup, &idle, dir, |_| {
        ran = true;
        Ok(())
    })
    .unwrap();
    assert!(ran);
    let active = Mutex::new(Some(steam_stream(dir)));
    let blocked =
        |_: &Path| -> Result<()> { panic!("the warm-up must leave an active or busy route alone") };
    assert!(recover_inner_with(&setup, &active, dir, blocked).is_err());
    let held = idle.lock().unwrap();
    assert!(recover_inner_with(&setup, &idle, dir, blocked).is_err());
    drop(held);
    let _held = setup.lock().unwrap();
    assert!(recover_inner_with(&setup, &idle, dir, blocked).is_err());
}

#[test]
fn steam_speakers_install_decisions_and_unlocked_execution() {
    let config = Config::default();
    assert!(!needs_steam_speakers_install_with(
        &config,
        &[steam_endpoint("{steam}")],
        true
    ));
    assert!(needs_steam_speakers_install_with(&config, &[], true));
    assert!(!needs_steam_speakers_install_with(&config, &[], false));
}

#[test]
fn disabled_virtual_sink_skips_inf_install_and_reenables_with_journal_safety() -> Result<()> {
    let steam_disabled = steam_endpoint("{steam-disabled}");
    assert!(has_disabled_virtual_sink(std::slice::from_ref(
        &steam_disabled
    )));
    assert!(!has_disabled_virtual_sink(&[user_sink_endpoint("{cable}")]));

    // Hardware ID multi-SZ encoding for ROOT\SteamStreamingSpeakers has double-NUL UTF-16LE end.
    let bytes = multi_sz_utf16_bytes(r"ROOT\SteamStreamingSpeakers");
    assert!(bytes.len().is_multiple_of(2));
    assert_eq!(&bytes[bytes.len() - 4..], &[0, 0, 0, 0]);
    let decoded = String::from_utf16(
        &bytes[..bytes.len() - 4]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect::<Vec<_>>(),
    )?;
    assert_eq!(decoded, r"ROOT\SteamStreamingSpeakers");

    // Candidate selection: finds disabled Steam Streaming Speakers when no active virtual sink exists.
    let speakers = Endpoint {
        id: "{speakers}".into(),
        name: "Haut-parleurs (High Definition Audio Device)".into(),
        description: "Haut-parleurs".into(),
        adapter: "High Definition Audio Device".into(),
        default: true,
        virtual_sink: false,
    };
    let default_cfg = Config::default();
    assert_eq!(
        disabled_virtual_sink_candidate(
            std::slice::from_ref(&speakers),
            std::slice::from_ref(&steam_disabled),
            &default_cfg
        )
        .map(|ep| ep.id.as_str()),
        Some("{steam-disabled}")
    );
    // Already active: does not re-enable anything.
    assert!(
        disabled_virtual_sink_candidate(
            &[speakers.clone(), steam_endpoint("{steam-active}")],
            std::slice::from_ref(&steam_disabled),
            &default_cfg
        )
        .is_none()
    );
    // Configured custom virtual_sink that is disabled is selected; when active, None.
    let custom_cfg = Config::parse("virtual_sink=VB-Audio Virtual Cable\n")?;
    let disabled_cable = user_sink_endpoint("{cable-disabled}");
    assert_eq!(
        disabled_virtual_sink_candidate(
            std::slice::from_ref(&speakers),
            std::slice::from_ref(&disabled_cable),
            &custom_cfg
        )
        .map(|ep| ep.id.as_str()),
        Some("{cable-disabled}")
    );
    assert!(
        disabled_virtual_sink_candidate(
            &[speakers, disabled_cable.clone()],
            std::slice::from_ref(&disabled_cable),
            &custom_cfg
        )
        .is_none()
    );

    // Re-enable helper arms the recovery journal BEFORE mutating endpoint visibility.
    let events = std::cell::RefCell::new(Vec::new());
    let mut polls = 0usize;
    let active = reenable_disabled_virtual_sink_with(
        &steam_disabled,
        || {
            events.borrow_mut().push("arm_journal".to_owned());
            Ok(())
        },
        |id, visible| {
            events
                .borrow_mut()
                .push(format!("visibility:{id}:{visible}"));
            Ok(())
        },
        || {
            polls += 1;
            Ok(vec![steam_disabled.clone()])
        },
        Duration::from_millis(200),
    )
    .map_err(|e| e.error)?;
    assert_eq!(active.len(), 1);
    assert_eq!(polls, 1);
    assert_eq!(
        *events.borrow(),
        vec![
            "arm_journal".to_owned(),
            "visibility:{steam-disabled}:true".to_owned(),
        ]
    );

    // If the re-enabled endpoint never appears active, visibility is rolled back to false.
    let mut rollback_events = Vec::new();
    let err = reenable_disabled_virtual_sink_with(
        &steam_disabled,
        || Ok(()),
        |id, visible| {
            rollback_events.push(format!("visibility:{id}:{visible}"));
            Ok(())
        },
        || Ok(Vec::new()),
        Duration::ZERO,
    )
    .unwrap_err();
    assert!(err.to_string().contains("did not become active"), "{err}");
    assert!(!err.journal_must_remain_armed);
    assert_eq!(
        rollback_events,
        vec![
            "visibility:{steam-disabled}:true".to_owned(),
            "visibility:{steam-disabled}:false".to_owned(),
        ]
    );

    // If arming the journal fails, visibility is never touched.
    let mut touched = false;
    assert!(
        reenable_disabled_virtual_sink_with(
            &steam_disabled,
            || bail!("disk full"),
            |_, _| {
                touched = true;
                Ok(())
            },
            || unreachable!(),
            Duration::ZERO,
        )
        .is_err()
    );
    assert!(!touched);
    Ok(())
}

#[test]
fn post_enable_enumeration_failure_with_failed_rollback_preserves_armed_recovery_journal()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let steam_disabled = steam_endpoint("{steam-disabled}");
    let before = roles(["{speakers}"; 3]);

    // 1. Post-enable enumeration error + FAILED rollback: rollback is attempted,
    //    `journal_must_remain_armed` is true, and `audio-recovery.json` keeps
    //    `reenabled_endpoint = Some("{steam-disabled}")` intact.
    let mut visibility_calls = Vec::new();
    let err = try_reenable_disabled_virtual_sink_with(
        dir.path(),
        &steam_disabled,
        None,
        &before,
        Default::default(),
        false,
        |_| Ok(()),
        |id, visible| {
            visibility_calls.push((id.to_owned(), visible));
            if visible {
                Ok(())
            } else {
                bail!("policy config service unavailable during rollback")
            }
        },
        || bail!("IMMDeviceEnumerator::EnumAudioEndpoints failed"),
        Duration::from_millis(50),
    )
    .unwrap_err();
    assert!(err.journal_must_remain_armed);
    assert_eq!(
        visibility_calls,
        vec![
            ("{steam-disabled}".to_owned(), true),
            ("{steam-disabled}".to_owned(), false),
        ]
    );
    let persisted = read_journal(dir.path())?;
    assert_eq!(
        persisted.reenabled_endpoint.as_deref(),
        Some("{steam-disabled}"),
        "failed rollback must leave armed recovery journal intact on disk"
    );
    assert_eq!(persisted.before, before);

    // 2. Post-enable enumeration error + SUCCEEDED rollback: clears the newly-armed
    //    `reenabled_endpoint` back to the prior state.
    let dir2 = tempfile::tempdir()?;
    let err2 = try_reenable_disabled_virtual_sink_with(
        dir2.path(),
        &steam_disabled,
        None,
        &before,
        Default::default(),
        false,
        |_| Ok(()),
        |_, _| Ok(()),
        || bail!("IMMDeviceEnumerator::EnumAudioEndpoints failed"),
        Duration::from_millis(50),
    )
    .unwrap_err();
    assert!(!err2.journal_must_remain_armed);
    let restored = read_journal(dir2.path())?;
    assert_eq!(restored.reenabled_endpoint, None);
    Ok(())
}

#[test]
fn refuses_second_disabled_sink_while_earlier_reenabled_endpoint_remains_armed() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let before = roles(["{speakers}"; 3]);
    let armed_journal = Journal {
        before: before.clone(),
        reenabled_endpoint: Some("{steam-disabled-a}".into()),
        ..Journal::default()
    };
    save(dir.path(), &armed_journal)?;

    let sink_b = steam_endpoint("{steam-disabled-b}");
    let mut marked = false;
    let mut visibility_calls = Vec::new();
    let mut refreshed = false;

    let err = try_reenable_disabled_virtual_sink_with(
        dir.path(),
        &sink_b,
        Some(&armed_journal),
        &before,
        Default::default(),
        false,
        |_| {
            marked = true;
            Ok(())
        },
        |id, visible| {
            visibility_calls.push((id.to_owned(), visible));
            Ok(())
        },
        || {
            refreshed = true;
            Ok(Vec::new())
        },
        Duration::from_millis(50),
    )
    .unwrap_err();

    assert!(err.journal_must_remain_armed);
    assert!(
        err.to_string().contains("{steam-disabled-a}"),
        "error should name the unresolved armed endpoint: {err}"
    );
    assert!(!marked, "must not re-mark audio when refusing second sink");
    assert!(
        visibility_calls.is_empty(),
        "must not toggle visibility for second disabled sink"
    );
    assert!(
        !refreshed,
        "must not poll endpoints for refused second sink"
    );

    let persisted = read_journal(dir.path())?;
    assert_eq!(
        persisted.reenabled_endpoint.as_deref(),
        Some("{steam-disabled-a}"),
        "earlier armed recovery obligation for sink A must remain untouched on disk"
    );
    assert_eq!(persisted.before, before);
    Ok(())
}

#[test]
fn headless_baseline_allows_redisabling_sole_reenabled_sink_while_preserving_deferrals()
-> Result<()> {
    let steam = steam_endpoint("{steam}");
    let usb_mic = Endpoint {
        id: "{usb-mic}".into(),
        name: "USB Mic".into(),
        description: "Microphone".into(),
        adapter: "USB Audio".into(),
        default: false,
        virtual_sink: false,
    };
    let usb_dac = Endpoint {
        id: "{usb-dac}".into(),
        name: "USB DAC".into(),
        description: "Speakers".into(),
        adapter: "USB Audio".into(),
        default: false,
        virtual_sink: false,
    };

    // 1. Pre-enable on a verified headless PC records `had_no_playback_endpoints = true`.
    let dir = tempfile::tempdir()?;
    let active = reenable(dir.path(), &steam, &[None, None, None], true)?;
    assert_eq!(active.len(), 1);
    let pre_journal = read_journal(dir.path())?;
    assert!(pre_journal.had_no_playback_endpoints);
    assert_eq!(pre_journal.reenabled_endpoint.as_deref(), Some("{steam}"));

    // 2. Teardown on that verified headless PC: `{steam}` is Windows' default AND the sole
    // active `eRender` playback endpoint (even when an active `eCapture` USB mic is in `all`).
    // Recovery MUST re-disable `{steam}` directly and clear the journal (#322).
    let journal = Journal {
        before: [None, None, None],
        applied: "{steam}".into(),
        reenabled_endpoint: Some("{steam}".into()),
        had_no_playback_endpoints: true,
        ..Journal::default()
    };
    save(dir.path(), &journal)?;
    let all_with_mic = vec![steam.clone(), usb_mic];
    let backend = HeadlessBackend::with_only(&steam);
    restore_with(dir.path(), &all_with_mic, false, &backend)?;
    assert_eq!(
        *backend.visibility_calls.lock().unwrap(),
        vec![("{steam}".to_owned(), false)]
    );
    assert!(!has_pending_playback(dir.path()));

    // 3. Enumeration error during recovery preserves deferral (fail-closed).
    save(dir.path(), &journal)?;
    backend.visibility_calls.lock().unwrap().clear();
    *backend.active_playback.lock().unwrap() = Err("COM enumeration failed".into());
    assert!(restore_with(dir.path(), &all_with_mic, false, &backend).is_err());
    assert!(backend.visibility_calls.lock().unwrap().is_empty());
    assert!(has_pending_playback(dir.path()));

    // 4. Another active playback endpoint present while `{steam}` is still default: defer.
    *backend.active_playback.lock().unwrap() = Ok(vec![steam.clone(), usb_dac]);
    assert!(restore_with(dir.path(), &all_with_mic, false, &backend).is_err());
    assert!(backend.visibility_calls.lock().unwrap().is_empty());

    // 5. Non-headless journal (`had_no_playback_endpoints = false`, e.g. saved speakers
    // offline or legacy journal lacking the field) STILL defers even when `{steam}` is sole.
    let legacy_json = r#"{"before":["{speakers}","{speakers}","{speakers}"],"applied":"{steam}","format":null,"reenabled_endpoint":"{steam}"}"#;
    let legacy_journal: Journal = serde_json::from_str(legacy_json)?;
    assert!(!legacy_journal.had_no_playback_endpoints);
    save(dir.path(), &legacy_journal)?;
    *backend.active_playback.lock().unwrap() = Ok(vec![steam]);
    assert!(restore_with(dir.path(), &all_with_mic, false, &backend).is_err());
    assert!(backend.visibility_calls.lock().unwrap().is_empty());
    Ok(())
}

#[test]
fn crash_after_reenabling_disabled_sink_preserves_original_speakers_across_second_acquire()
-> Result<()> {
    let speakers = roles(["{hdmi-speakers}"; 3]);

    // Case 1: Steam Streaming Speakers disabled -> re-enabled, then host crashes BEFORE
    // writing `applied` (journal has `applied: ""`, `reenabled_endpoint: Some("{steam}")`).
    let dir = tempfile::tempdir()?;
    let steam_disabled = steam_endpoint("{steam}");
    reenable(dir.path(), &steam_disabled, &speakers, false)?;

    let pending_after_crash = pending(dir.path()).expect("pre-enable journal must be pending");
    assert!(pending_after_crash.applied.is_empty());
    assert_eq!(
        pending_after_crash.reenabled_endpoint.as_deref(),
        Some("{steam}")
    );
    assert_eq!(pending_after_crash.before, speakers);

    // Second stream acquire runs while `{hdmi-speakers}` is temporarily offline and Windows
    // made `{steam}` the default playback endpoint: `originals()` and `snapshot_defaults()`
    // MUST preserve `{hdmi-speakers}` instead of overwriting `before` with empty / `{steam}` (#322).
    let all_steam_only = [steam_disabled];
    let current_on_steam = roles(["{steam}"; 3]);
    assert_eq!(
        snapshot_defaults(
            current_on_steam,
            Some(&pending_after_crash),
            &all_steam_only,
            None
        ),
        speakers
    );
    // Also preserved if Windows reports `None` for an offline role.
    assert_eq!(
        snapshot_defaults(
            roles(["{steam}", "", ""]),
            Some(&pending_after_crash),
            &all_steam_only,
            None
        ),
        speakers
    );
    // A role the user explicitly moved to another device keeps the user's choice.
    assert_eq!(
        snapshot_defaults(
            roles(["{steam}", "{steam}", "{usb-headset}"]),
            Some(&pending_after_crash),
            &all_steam_only,
            None
        ),
        roles(["{hdmi-speakers}", "{hdmi-speakers}", "{usb-headset}"])
    );

    // Case 2: Custom third-party disabled virtual sink (`{vb-cable}`, NOT host-owned by name)
    // crashes right after re-enable with `applied: ""`: `originals()` treats
    // `reenabled_endpoint` as owned and STILL preserves `{hdmi-speakers}`!
    let custom_dir = tempfile::tempdir()?;
    let cable = user_sink_endpoint("{vb-cable}");
    reenable(custom_dir.path(), &cable, &speakers, false)?;
    let custom_pending = pending(custom_dir.path()).expect("custom pre-enable journal pending");
    assert!(custom_pending.applied.is_empty());
    assert_eq!(
        custom_pending.reenabled_endpoint.as_deref(),
        Some("{vb-cable}")
    );
    let all_cable_only = [cable];
    let current_on_cable = roles(["{vb-cable}"; 3]);
    assert_eq!(
        snapshot_defaults(
            current_on_cable,
            Some(&custom_pending),
            &all_cable_only,
            None
        ),
        speakers
    );
    Ok(())
}

#[test]
fn headless_custom_non_steam_sink_reacquisition_preserves_empty_baseline_and_redisables()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let cable = user_sink_endpoint("{vb-cable}");
    assert!(!cable.virtual_sink);
    assert!(!host_owned(std::slice::from_ref(&cable), "{vb-cable}"));

    // 1. First acquire on verified headless PC re-enables disabled custom sink `{vb-cable}`,
    //    recording `before: [None, None, None]` and `had_no_playback_endpoints: true`.
    let active = reenable(dir.path(), &cable, &[None, None, None], true)?;
    assert_eq!(active.len(), 1);
    let pending_pre_apply = pending(dir.path()).expect("headless pre-enable journal pending");
    assert!(pending_pre_apply.had_no_playback_endpoints);
    assert_eq!(
        pending_pre_apply.reenabled_endpoint.as_deref(),
        Some("{vb-cable}")
    );
    assert_eq!(pending_pre_apply.before, [None, None, None]);

    // 2. Windows activates `{vb-cable}` and makes it default for all 3 roles. Reacquisition
    //    (both after pre-enable crash with `applied: ""` and with `applied: "{vb-cable}"`)
    //    MUST preserve `[None, None, None]` instead of promoting `{vb-cable}` to `before`.
    let current_on_cable = roles(["{vb-cable}"; 3]);
    let all_cable_only = [cable.clone()];
    let reacquired_before = snapshot_defaults(
        current_on_cable.clone(),
        Some(&pending_pre_apply),
        &all_cable_only,
        None,
    );
    assert_eq!(
        reacquired_before,
        [None, None, None],
        "headless custom sink must not become its own restoration target"
    );

    let pending_applied = Journal {
        applied: "{vb-cable}".into(),
        ..pending_pre_apply
    };
    assert_eq!(
        snapshot_defaults(
            current_on_cable,
            Some(&pending_applied),
            &all_cable_only,
            None
        ),
        [None, None, None]
    );

    // A role the user moved to a real attached device keeps that real device while roles
    // still on `{vb-cable}` remain `None`.
    assert_eq!(
        snapshot_defaults(
            roles(["{vb-cable}", "{usb-dac}", "{vb-cable}"]),
            Some(&pending_applied),
            &all_cable_only,
            None,
        ),
        roles(["", "{usb-dac}", ""])
    );

    // 3. Teardown with the reacquired journal cleanly re-disables `{vb-cable}` and clears
    //    `audio-recovery.json`.
    let reacquired_journal = Journal {
        before: reacquired_before,
        applied: "{vb-cable}".into(),
        reenabled_endpoint: Some("{vb-cable}".into()),
        had_no_playback_endpoints: true,
        ..Journal::default()
    };
    save(dir.path(), &reacquired_journal)?;
    let backend = HeadlessBackend::with_only(&cable);
    restore_with(dir.path(), &all_cable_only, false, &backend)?;
    assert_eq!(
        *backend.visibility_calls.lock().unwrap(),
        vec![("{vb-cable}".to_owned(), false)]
    );
    assert!(!has_pending_playback(dir.path()));
    Ok(())
}

#[test]
fn speakers_install_is_journaled_before_the_driver_and_survives_late_promotion() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let _fixture = install_fixture();
    let users = roles(["pc", "pc", "headset"]);
    let steam = steam_endpoint("steam");
    steam_speakers_with(
        dir.path(),
        Some(&driver(1)),
        |_| Ok(users.clone()),
        vec![],
        |_| {
            assert_eq!(
                pending(dir.path()).expect("before driver setup").before,
                users
            );
            true
        },
        || Ok(vec![steam.clone()]),
        Duration::ZERO,
        || {},
    )?;
    // The host dies after seeing the new endpoint but before Windows promotes it.
    *STEAM_INSTALL.lock().unwrap() = None;
    assert!(has_pending_playback(dir.path()));
    let mut pc = steam.clone();
    pc.name = "PC".into();
    pc.adapter = "Sound card".into();
    pc.virtual_sink = false;
    pc.id = "pc".into();
    let mut headset = pc.clone();
    headset.id = "headset".into();
    let all = [steam, pc, headset];
    let backend = FakeRestoreBackend {
        outputs: None,
        playback: Mutex::new(users.clone()),
        capture: Default::default(),
        unplugged: Default::default(),
    };
    let _ = restore_with(dir.path(), &all, false, &backend);
    assert!(
        has_pending_playback(dir.path()),
        "a single early read proves nothing"
    );
    *backend.playback.lock().unwrap() = roles(["steam"; 3]);
    let mut saved = pending(dir.path()).unwrap();
    saved.install_until = Some(std::time::UNIX_EPOCH);
    save(dir.path(), &saved)?;
    assert!(restore_with(dir.path(), &all[..1], false, &backend).is_err());
    assert!(has_pending_playback(dir.path()), "the TV is still off");
    restore_with(dir.path(), &all, false, &backend)?;
    assert!(!has_pending_playback(dir.path()));
    assert_eq!(backend.defaults_for(eRender)?, users);
    Ok(())
}

#[test]
fn failed_install_samples_under_setup_and_stops_waiting_before_replay() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let _fixture = install_fixture();
    let before = roles(["new"; 3]);
    steam_speakers_with(
        dir.path(),
        Some(&driver(1)),
        |_| {
            assert!(PLAYBACK_SETUP.try_lock().is_err());
            assert!(ACTIVE.try_lock().is_err());
            Ok(before.clone())
        },
        vec![],
        |_| {
            assert_eq!(pending(dir.path()).unwrap().before, before);
            assert!(PLAYBACK_SETUP.try_lock().is_ok());
            assert!(ACTIVE.try_lock().is_ok());
            false
        },
        || unreachable!(),
        Duration::ZERO,
        || {
            assert!(STEAM_INSTALL.lock().unwrap().is_none());
            assert!(
                pending(dir.path()).unwrap().install_until.unwrap() <= std::time::SystemTime::now()
            );
        },
    )?;
    Ok(())
}

#[test]
fn install_settling_waits_for_install_until_flushes_when_due_and_ignores_unrelated_journals() {
    let dir = tempfile::tempdir().unwrap();
    let now = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(100);

    // No pending playback journal -> not settling.
    assert!(!install_settling_with(
        dir.path(),
        now,
        |_| false,
        |_| panic!("should not read when not pending"),
        |_| panic!("should not flush when not pending"),
    ));

    // Unrelated pending journal (e.g. powered-off HDMI TV with install_until: None) -> not settling.
    assert!(!install_settling_with(
        dir.path(),
        now,
        |_| true,
        |_| Some(Journal {
            applied: "steam".into(),
            install_until: None,
            ..Journal::default()
        }),
        |_| panic!("must not flush unrelated journal"),
    ));

    // Active install_until in the future -> settling, no premature flush.
    assert!(install_settling_with(
        dir.path(),
        now,
        |_| true,
        |_| Some(Journal {
            install_until: Some(now + Duration::from_secs(3)),
            ..Journal::default()
        }),
        |_| panic!("must not flush before install_until expires"),
    ));

    // Expired install_until -> flushes once and clears settling.
    let flushed = std::cell::Cell::new(false);
    assert!(!install_settling_with(
        dir.path(),
        now,
        |_| true,
        |_| {
            if flushed.get() {
                None
            } else {
                Some(Journal {
                    install_until: Some(now - Duration::from_secs(1)),
                    ..Journal::default()
                })
            }
        },
        |_| flushed.set(true),
    ));
    assert!(flushed.get());

    // Active STEAM_INSTALL marks the directory as running until cleared.
    let _fixture = install_fixture();
    assert!(!steam_install_running(dir.path()));
    *STEAM_INSTALL.lock().unwrap() = Some(SteamInstall::Installing {
        directory: dir.path().to_path_buf(),
        before: Default::default(),
        inf: None,
    });
    assert!(steam_install_running(dir.path()));
    *STEAM_INSTALL.lock().unwrap() = None;
    assert!(!steam_install_running(dir.path()));
}

#[test]
fn created_steam_speakers_record_skips_preexisting_or_unreadable_and_keeps_when_used_or_uncertain()
{
    let dir = tempfile::tempdir().unwrap();
    let sample = CreatedSteamSpeakers {
        instance_id: r"ROOT\STEAMSTREAMINGSPEAKERS\0000".into(),
        first_install_filetime: Some(1_000_000_000),
        install_filetime: Some(1_000_000_000),
        created_unix_secs: Some(1_700_000_000),
    };

    // Pre-existing device (identity = None) or missing FirstInstallDate is never recorded.
    let mut committed = 0;
    finalize_created_devnode(dir.path(), None, || committed += 1);
    finalize_created_devnode(
        dir.path(),
        Some(CreatedSteamSpeakers {
            first_install_filetime: None,
            ..sample.clone()
        }),
        || committed += 1,
    );
    assert_eq!(committed, 2);
    assert_eq!(read_created_steam_speakers(dir.path()).unwrap(), None);

    // Created device with readable FirstInstallDate is recorded beside audio-recovery.json.
    finalize_created_devnode(dir.path(), Some(sample.clone()), || committed += 1);
    assert_eq!(committed, 3);
    assert!(dir.path().join(CREATED_SPEAKERS_FILE).is_file());
    assert_eq!(
        read_created_steam_speakers(dir.path()).unwrap().as_ref(),
        Some(&sample)
    );

    // Unchanged and unused -> safe to remove (returns None).
    let unchanged = CreatedSteamSpeakers {
        instance_id: r"root\steamstreamingspeakers\0000".into(),
        first_install_filetime: Some(1_000_000_000),
        install_filetime: Some(1_000_000_000 + INSTALL_DATE_GRACE_TICKS),
        created_unix_secs: None,
    };
    assert_eq!(
        keep_steam_speakers_reason(&sample, Some(&unchanged), false, false, false),
        None
    );

    // Missing / different instance ID, missing FirstInstallDate (recorded or current),
    // recreated, reinstalled, in-use/unknown, Steam log usage, or another host -> keep!
    for (recorded, current, in_use, steam_log, other_host) in [
        (sample.clone(), None, false, false, false),
        (
            sample.clone(),
            Some(CreatedSteamSpeakers {
                instance_id: r"ROOT\STEAMSTREAMINGSPEAKERS\0001".into(),
                ..unchanged.clone()
            }),
            false,
            false,
            false,
        ),
        (
            CreatedSteamSpeakers {
                first_install_filetime: None,
                ..sample.clone()
            },
            Some(unchanged.clone()),
            false,
            false,
            false,
        ),
        (
            sample.clone(),
            Some(CreatedSteamSpeakers {
                first_install_filetime: None,
                ..unchanged.clone()
            }),
            false,
            false,
            false,
        ),
        (
            sample.clone(),
            Some(CreatedSteamSpeakers {
                first_install_filetime: Some(2_000_000_000),
                ..unchanged.clone()
            }),
            false,
            false,
            false,
        ),
        (
            sample.clone(),
            Some(CreatedSteamSpeakers {
                install_filetime: Some(1_000_000_000 + INSTALL_DATE_GRACE_TICKS + 1),
                ..unchanged.clone()
            }),
            false,
            false,
            false,
        ),
        (sample.clone(), Some(unchanged.clone()), true, false, false),
        (sample.clone(), Some(unchanged.clone()), false, true, false),
        (sample.clone(), Some(unchanged.clone()), false, false, true),
    ] {
        assert!(
            keep_steam_speakers_reason(&recorded, current.as_ref(), in_use, steam_log, other_host)
                .is_some(),
            "expected keep for in_use={in_use} steam_log={steam_log} other_host={other_host}"
        );
    }

    // Steam streaming_log.txt detection: ignores absent/unrelated/older logs, catches Remote Play.
    let steam_root = tempfile::tempdir().unwrap();
    let logs = steam_root.path().join("logs");
    std::fs::create_dir(&logs).unwrap();
    let roots = [steam_root.path().to_path_buf()];
    assert!(!steam_used_speakers_in_logs(&roots, Some(0)));
    std::fs::write(logs.join("streaming_log.txt"), "Initializing streaming\n").unwrap();
    assert!(!steam_used_speakers_in_logs(&roots, Some(0)));
    std::fs::write(
        logs.join("streaming_log.txt"),
        "Starting stream\nUsing audio device: Speakers (Steam Streaming Speakers)\n",
    )
    .unwrap();
    assert!(steam_used_speakers_in_logs(&roots, Some(0)));
    assert!(!steam_used_speakers_in_logs(&roots, Some(u64::MAX)));
}

#[test]
fn prepare_workstation_speakers_primes_only_virtual_sink_before_quiet_and_tolerates_failure() {
    use butterpollo_session::workstation::supervisor::SoundSettle;
    use std::cell::{Cell, RefCell};

    let mk = |id: &str, name: &str, virtual_sink: bool| Endpoint {
        id: id.into(),
        name: name.into(),
        description: "Speakers".into(),
        adapter: if virtual_sink {
            "Steam Streaming Speakers"
        } else {
            "High Definition Audio Device"
        }
        .into(),
        default: !virtual_sink,
        virtual_sink,
    };
    let physical = mk("hda-1", "Speakers (High Definition Audio Device)", false);
    let headset = mk("usb-1", "Headset Earphone", false);
    let virtual_speakers = mk("steam-1", "Speakers (Steam Streaming Speakers)", true);

    // 1. Own devices are never selected for priming; only our virtual sink is.
    assert_eq!(
        virtual_sink_to_prime(&[physical.clone(), headset.clone()]),
        None
    );
    assert_eq!(
        virtual_sink_to_prime(&[physical.clone(), virtual_speakers.clone(), headset.clone()]),
        Some("steam-1")
    );

    // 2. Order (install -> prime virtual sink once -> quiet -> password/check) and
    //    counter-proof: first activation of a freshly-installed endpoint emits lazy
    //    property writes (e.g. OEMFormat / cached mix format). Priming drains that
    //    first-open stir BEFORE the quiet wait so the subsequent check sees 0 stirs.
    let order = RefCell::new(Vec::<&'static str>::new());
    let primed_once = Cell::new(false);
    let open_emits_first_open_stir = |id: &str| -> bool {
        assert_eq!(id, "steam-1", "must never open the player's own device");
        !primed_once.replace(true)
    };
    let installed = RefCell::new(vec![physical.clone()]);
    let outcome = prepare_workstation_speakers_with(
        || true,
        || {
            order.borrow_mut().push("install");
            installed.borrow_mut().push(virtual_speakers.clone());
            Ok(())
        },
        || virtual_sink_to_prime(&installed.borrow()).map(str::to_owned),
        |id| {
            order.borrow_mut().push("prime");
            assert!(
                open_emits_first_open_stir(id),
                "priming must be the very first open so lazy property writes happen before settle"
            );
            Ok(())
        },
        || {
            order.borrow_mut().push("quiet");
            SoundSettle::Still
        },
    );
    order.borrow_mut().push("password_and_check");
    assert_eq!(outcome, SoundSettle::Still);
    assert_eq!(
        *order.borrow(),
        vec!["install", "prime", "quiet", "password_and_check"]
    );
    assert!(
        !open_emits_first_open_stir("steam-1"),
        "after priming, the check's open must not trigger first-open property churn"
    );

    // 3. When no virtual sink exists, priming is skipped and the player's own
    //    device is untouched.
    let mut primed = false;
    let outcome = prepare_workstation_speakers_with(
        || true,
        || Ok(()),
        || virtual_sink_to_prime(&[physical.clone(), headset.clone()]).map(str::to_owned),
        |_| {
            primed = true;
            Ok(())
        },
        || SoundSettle::Still,
    );
    assert!(!primed);
    assert_eq!(outcome, SoundSettle::Still);

    // 4. A priming failure is logged and non-fatal: settle still runs as today.
    let mut waited = false;
    let outcome = prepare_workstation_speakers_with(
        || true,
        || Ok(()),
        || Some("steam-1".into()),
        |_| Err(anyhow::anyhow!("device busy")),
        || {
            waited = true;
            SoundSettle::Still
        },
    );
    assert!(waited);
    assert_eq!(outcome, SoundSettle::Still);
}
