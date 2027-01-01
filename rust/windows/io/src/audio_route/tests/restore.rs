//! Unit tests for crash-recovery journal persistence, endpoint default restoration, and format deferral.

use super::*;

fn roles_of(id: &str) -> [Option<String>; 3] {
    std::array::from_fn(|_| Some(id.into()))
}

fn endpoint(id: &str, name: &str, description: &str, adapter: &str) -> Endpoint {
    Endpoint {
        id: id.into(),
        name: name.into(),
        description: description.into(),
        adapter: adapter.into(),
        default: false,
        virtual_sink: false,
    }
}

fn format_change(id: &str, before: Vec<u8>, applied: Vec<u8>) -> FormatChange {
    FormatChange {
        id: id.into(),
        before,
        applied,
        speakers_before: None,
        speaker_rollback_pending: false,
    }
}

fn playback_journal(
    before: [Option<String>; 3],
    applied: &str,
    format: Option<FormatChange>,
) -> Journal {
    Journal {
        before,
        applied: applied.into(),
        format,
        capture_before: Default::default(),
        reenabled_endpoint: None,
        had_no_playback_endpoints: false,
        ..Journal::default()
    }
}

fn fake_backend(playback: [Option<String>; 3], unplugged: &[&str]) -> FakeRestoreBackend {
    FakeRestoreBackend {
        outputs: None,
        playback: Mutex::new(playback),
        capture: Mutex::new(Default::default()),
        unplugged: Mutex::new(unplugged.iter().map(|id| (*id).into()).collect()),
    }
}

fn format_backend(
    playback: [Option<String>; 3],
    capture: [Option<String>; 3],
    missing: &[&str],
    unplugged: &[&str],
    current_format: Vec<u8>,
    fail_set_format: bool,
) -> FormatTrackingRestoreBackend {
    FormatTrackingRestoreBackend {
        playback: Mutex::new(playback),
        capture: Mutex::new(capture),
        missing: Mutex::new(missing.iter().map(|id| (*id).into()).collect()),
        unplugged: Mutex::new(unplugged.iter().map(|id| (*id).into()).collect()),
        current_format: Mutex::new(current_format),
        fail_set_format: Mutex::new(fail_set_format),
        format_reads: std::sync::atomic::AtomicUsize::new(0),
        set_format_calls: Mutex::new(Vec::new()),
    }
}

#[test]
fn saved_defaults_restore_attempts_every_playback_and_recording_role_despite_errors() {
    let saved = [
        [
            Some("spk-console".into()),
            Some("spk-media".into()),
            Some("spk-comms".into()),
        ],
        [
            Some("mic-console".into()),
            Some("mic-media".into()),
            Some("mic-comms".into()),
        ],
    ];
    let mut attempted = Vec::new();
    let err = restore_saved_defaults(
        &saved,
        |flow| {
            Ok(if flow == eRender {
                roles_of("steam-spk")
            } else {
                [
                    Some("steam-mic".into()),
                    Some("mic-media".into()), // unchanged: must be skipped
                    Some("steam-mic".into()),
                ]
            })
        },
        |device, role| {
            attempted.push((device.to_string(), role));
            if device == "spk-console" {
                bail!("console speaker offline");
            }
            if device == "mic-console" {
                bail!("console mic offline");
            }
            Ok(())
        },
    )
    .unwrap_err();
    // First error is retained and returned.
    assert!(err.to_string().contains("console speaker offline"), "{err}");
    // All remaining playback AND recording roles were still attempted.
    assert_eq!(
        attempted,
        vec![
            ("spk-console".into(), eConsole),
            ("spk-media".into(), eMultimedia),
            ("spk-comms".into(), eCommunications),
            ("mic-console".into(), eConsole),
            ("mic-comms".into(), eCommunications),
        ]
    );
}

#[test]
fn restore_keeps_journal_when_windows_ignores_set_default_for_unplugged_device() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let all = vec![
        endpoint(
            "{hdmi-tv}",
            "LG TV (AMD HDMI)",
            "LG TV",
            "AMD High Definition Audio",
        ),
        Endpoint {
            default: true,
            virtual_sink: true,
            ..endpoint(
                "{steam}",
                "Speakers (Steam Streaming Speakers)",
                "Speakers",
                "Steam Streaming Speakers",
            )
        },
        endpoint("{headset}", "Headphones (USB)", "Headphones", "USB Audio"),
    ];
    let journal = playback_journal(
        [
            Some("{hdmi-tv}".into()),
            Some("{hdmi-tv}".into()),
            Some("{headset}".into()),
        ],
        "{steam}",
        None,
    );
    save(dir.path(), &journal)?;

    let backend = fake_backend(roles_of("{steam}"), &["{hdmi-tv}"]);

    // First attempt while HDMI TV is powered off: Communications restores to USB
    // Headset, Console/Multimedia silently stay on Steam Streaming Speakers.
    // restore_with must fail and keep the journal pending!
    let err = restore_with(dir.path(), &all, false, &backend).unwrap_err();
    assert!(
        err.to_string().contains("kept the host audio endpoint"),
        "{err:#}"
    );
    assert!(
        has_pending_playback(dir.path()),
        "journal must remain pending until unplugged HDMI TV restores"
    );
    assert_eq!(
        *backend.playback.lock().unwrap(),
        [
            Some("{steam}".into()),
            Some("{steam}".into()),
            Some("{headset}".into()),
        ]
    );

    // TV turns back on -> retry restores Console/Multimedia and clears journal.
    backend.unplugged.lock().unwrap().clear();
    restore_with(dir.path(), &all, false, &backend)?;
    assert!(!has_pending_playback(dir.path()));
    assert_eq!(
        *backend.playback.lock().unwrap(),
        [
            Some("{hdmi-tv}".into()),
            Some("{hdmi-tv}".into()),
            Some("{headset}".into()),
        ]
    );
    Ok(())
}

#[test]
fn restore_does_not_call_set_default_for_an_absent_target() -> Result<()> {
    // The saved device is powered off, so it is not among the active endpoints at all.
    // Restore must not call SetDefaultEndpoint for it: Windows fires default-change
    // notifications for the attempt, and the watcher would retry on every debounce
    // forever, spamming device changes (#259). The journal stays pending instead.
    let dir = tempfile::tempdir()?;
    let steam = Endpoint {
        default: true,
        virtual_sink: true,
        ..endpoint(
            "{steam}",
            "Speakers (Steam Streaming Speakers)",
            "Speakers",
            "Steam Streaming Speakers",
        )
    };
    let headset = endpoint("{headset}", "Headphones (USB)", "Headphones", "USB Audio");
    let all = vec![steam.clone(), headset.clone()];
    let journal = playback_journal(
        [
            Some("{hdmi-tv}".into()),
            Some("{hdmi-tv}".into()),
            Some("{headset}".into()),
        ],
        "{steam}",
        None,
    );
    save(dir.path(), &journal)?;
    let backend = fake_backend(roles_of("{steam}"), &[]);

    let err = restore_with(dir.path(), &all, false, &backend).unwrap_err();
    assert!(
        err.to_string().contains("still waiting for its device"),
        "{err:#}"
    );
    assert!(
        has_pending_playback(dir.path()),
        "journal stays pending while the device is absent"
    );
    // The present headset role restored; the absent TV roles were never set (the fake
    // would have applied them, which is exactly the call that must not happen).
    assert_eq!(
        *backend.playback.lock().unwrap(),
        [
            Some("{steam}".into()),
            Some("{steam}".into()),
            Some("{headset}".into()),
        ]
    );

    // The TV returns: the retry restores everything and clears the journal.
    let mut all = all;
    all.push(endpoint(
        "{hdmi-tv}",
        "LG TV (AMD HDMI)",
        "LG TV",
        "AMD High Definition Audio",
    ));
    restore_with(dir.path(), &all, false, &backend)?;
    assert!(!has_pending_playback(dir.path()));
    assert_eq!(
        *backend.playback.lock().unwrap(),
        [
            Some("{hdmi-tv}".into()),
            Some("{hdmi-tv}".into()),
            Some("{headset}".into()),
        ]
    );
    Ok(())
}

#[test]
fn a_device_picked_during_the_stream_and_gone_by_its_end_does_not_strand_the_sound() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let steam = steam_endpoint("{steam}");
    let speakers = endpoint("{speakers}", "Speakers (Realtek)", "Speakers", "Realtek");
    let headset = endpoint("{headset}", "Headphones (USB)", "Headphones", "USB Audio");
    let controller = endpoint(
        "{controller}",
        "Speakers (DualSense Wireless Controller)",
        "Speakers",
        "DualSense Wireless Controller",
    );
    let mut journal = playback_journal(roles_of("{speakers}"), "{steam}", None);

    // Windows made the forwarded controller's speaker the default: nobody chose it.
    let all = [steam.clone(), speakers.clone(), controller];
    assert!(!journal.adopt(&roles_of("{controller}"), &all, "{steam}", |_| false));
    assert_eq!(journal.before, roles_of("{speakers}"));

    // The user picks a headset, which is what goes back while it is there.
    let all = [steam.clone(), speakers.clone(), headset];
    assert!(journal.adopt(&roles_of("{headset}"), &all, "{steam}", |_| false));
    save(dir.path(), &journal)?;
    let backend = fake_backend(roles_of("{steam}"), &[]);
    restore_with(dir.path(), &all, false, &backend)?;
    assert_eq!(*backend.playback.lock().unwrap(), roles_of("{headset}"));

    // Unplugged by the end of the stream: the speakers from before it go back.
    save(dir.path(), &journal)?;
    let backend = fake_backend(roles_of("{steam}"), &[]);
    restore_with(dir.path(), &[steam, speakers], false, &backend)?;
    assert_eq!(*backend.playback.lock().unwrap(), roles_of("{speakers}"));
    assert!(!has_pending_playback(dir.path()));
    Ok(())
}

#[test]
fn a_controllers_speaker_left_as_the_default_gives_way_to_the_users_device() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let all = [
        steam_endpoint("{steam}"),
        endpoint("{speakers}", "Speakers (Realtek)", "Speakers", "Realtek"),
        endpoint(
            "{controller}",
            "Speakers (DualSense Wireless Controller)",
            "Speakers",
            "DualSense Wireless Controller",
        ),
    ];
    // (the user's device, the default when the stream ends)
    for (before, current) in [
        // Windows moved to the controller, which stays plugged in for a while.
        ("{speakers}", "{controller}"),
        // The user played on the controller before the stream: it stays, or goes back.
        ("{controller}", "{controller}"),
        ("{controller}", "{steam}"),
    ] {
        save(
            dir.path(),
            &playback_journal(roles_of(before), "{steam}", None),
        )?;
        let backend = fake_backend(roles_of(current), &[]);
        let (result, switched) = restore_with_logging_lock_report(
            &Mutex::new(()),
            dir.path(),
            &all,
            false,
            &backend,
            false,
        );
        result?;
        assert_eq!(*backend.playback.lock().unwrap(), roles_of(before));
        assert_eq!(switched, before != current, "{before} from {current}");
        assert!(!has_pending_playback(dir.path()));
    }
    Ok(())
}

/// A PC with a controller of its own, plugged in since `plugged_in`.
struct OwnController {
    pc: FakeRestoreBackend,
    plugged_in: std::time::SystemTime,
}

impl RestoreBackend for OwnController {
    fn defaults_for(&self, flow: EDataFlow) -> Result<[Option<String>; 3]> {
        self.pc.defaults_for(flow)
    }
    fn set_default(&self, id: &str, role: ERole) -> Result<()> {
        self.pc.set_default(id, role)
    }
    fn format(&self, id: &str) -> Result<Vec<u8>> {
        self.pc.format(id)
    }
    fn set_format(&self, id: &str, format: &[u8]) -> Result<()> {
        self.pc.set_format(id, format)
    }
    fn plugged_in_before(&self, id: &str, moment: std::time::SystemTime) -> bool {
        id == "{controller}" && self.plugged_in < moment
    }
}

#[test]
fn the_speaker_of_the_pcs_own_controller_stays_when_the_user_picked_it() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let steam = steam_endpoint("{steam}");
    let speakers = endpoint("{speakers}", "Speakers (Realtek)", "Speakers", "Realtek");
    let controller = endpoint(
        "{controller}",
        "Speakers (DualSense Wireless Controller)",
        "Speakers",
        "DualSense Wireless Controller",
    );
    let all = [steam, speakers.clone(), controller.clone()];

    // Picked while the stream keeps its own speakers the default.
    let mut journal = playback_journal(roles_of("{speakers}"), "{steam}", None);
    let plugged_in = |id: &str| id == "{controller}";
    // Without the stream's speakers Windows had to pick a default itself.
    let gone = [speakers, controller];
    assert!(!journal.adopt(&roles_of("{controller}"), &gone, "{steam}", plugged_in));
    assert!(journal.adopt(&roles_of("{controller}"), &all, "{steam}", plugged_in));
    save(dir.path(), &journal)?;
    let backend = fake_backend(roles_of("{steam}"), &[]);
    restore_with(dir.path(), &all, false, &backend)?;
    assert_eq!(*backend.playback.lock().unwrap(), roles_of("{controller}"));

    // Picked when nothing watches the default any more, as after the stream while its game runs.
    let taken = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
    let hour = Duration::from_secs(3600);
    for (plugged_in, taken_at, stays) in [
        (taken - Duration::from_secs(500), Some(taken), true),
        // Plugged in since: Windows can have made it the default.
        (taken + hour, Some(taken), false),
        // Written by a host before 8.0.2.
        (taken - Duration::from_secs(500), None, false),
    ] {
        save(
            dir.path(),
            &Journal {
                taken_at,
                ..playback_journal(roles_of("{speakers}"), "{steam}", None)
            },
        )?;
        let backend = OwnController {
            pc: fake_backend(roles_of("{controller}"), &[]),
            plugged_in,
        };
        restore_with(dir.path(), &all, false, &backend)?;
        assert_eq!(
            *backend.pc.playback.lock().unwrap(),
            roles_of(if stays { "{controller}" } else { "{speakers}" }),
            "{plugged_in:?} {taken_at:?}"
        );
        assert!(!has_pending_playback(dir.path()));
    }
    Ok(())
}

#[test]
fn restore_attempts_targets_when_enumeration_came_back_empty() -> Result<()> {
    // An empty endpoint list is a failed enumeration, not proof the saved
    // device is absent: the restore must still be attempted instead of
    // blocking on a device that may well be there.
    let dir = tempfile::tempdir()?;
    let journal = playback_journal(
        [
            Some("{hdmi-tv}".into()),
            Some("{hdmi-tv}".into()),
            Some("{headset}".into()),
        ],
        "{steam}",
        None,
    );
    save(dir.path(), &journal)?;
    let backend = fake_backend(roles_of("{steam}"), &[]);

    restore_with(dir.path(), &[], false, &backend)?;
    assert!(!has_pending_playback(dir.path()));
    assert_eq!(
        *backend.playback.lock().unwrap(),
        [
            Some("{hdmi-tv}".into()),
            Some("{hdmi-tv}".into()),
            Some("{headset}".into()),
        ]
    );
    Ok(())
}

#[test]
fn restore_clears_journal_without_hijacking_when_user_manually_picks_another_speaker() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let all = vec![
        endpoint("{hdmi-tv}", "LG TV", "LG TV", "HDMI"),
        Endpoint {
            virtual_sink: true,
            ..endpoint(
                "{steam}",
                "Speakers (Steam Streaming Speakers)",
                "Speakers",
                "Steam Streaming Speakers",
            )
        },
        Endpoint {
            default: true,
            ..endpoint("{headphones}", "Headphones", "Headphones", "USB")
        },
    ];
    let journal = playback_journal(roles_of("{hdmi-tv}"), "{steam}", None);
    save(dir.path(), &journal)?;

    // User manually switched all roles away from Steam Streaming Speakers to Headphones.
    let backend = fake_backend(roles_of("{headphones}"), &[]);

    restore_with(dir.path(), &all, false, &backend)?;
    assert!(
        !has_pending_playback(dir.path()),
        "journal must clear once user chose a non-host device so TV turning on later never hijacks it"
    );
    assert_eq!(*backend.playback.lock().unwrap(), roles_of("{headphones}"));
    Ok(())
}

#[test]
fn restore_microphone_keeps_journal_when_windows_ignores_set_default() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let journal = butterpollo_media_policy::audio_defaults::MicrophoneDefaults::new(
        roles_of("{usb-mic}"),
        "{steam-mic}".into(),
        None,
    );
    butterpollo_session::state::write_json(&microphone_path(dir.path()), &Some(&journal))?;

    let current = Mutex::new(roles_of("{steam-mic}"));
    let unplugged = Mutex::new(true);

    // Unplugged USB mic: SetDefaultEndpoint returns Ok(()) but Windows keeps Steam Mic.
    let err = restore_microphone_with(
        dir.path(),
        || Ok(current.lock().unwrap().clone()),
        |id, role| {
            if !*unplugged.lock().unwrap() {
                let index = ROLES.iter().position(|r| *r == role).unwrap();
                current.lock().unwrap()[index] = Some(id.to_owned());
            }
            Ok(())
        },
    )
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("restoring the previous microphone"),
        "{err:#}"
    );
    assert!(microphone_pending(dir.path())?.is_some());

    // USB mic reconnects -> retry restores and clears journal.
    *unplugged.lock().unwrap() = false;
    restore_microphone_with(
        dir.path(),
        || Ok(current.lock().unwrap().clone()),
        |id, role| {
            let index = ROLES.iter().position(|r| *r == role).unwrap();
            current.lock().unwrap()[index] = Some(id.to_owned());
            Ok(())
        },
    )?;
    assert!(microphone_pending(dir.path())?.is_none());
    assert_eq!(*current.lock().unwrap(), roles_of("{usb-mic}"));
    Ok(())
}

#[test]
fn restore_microphone_does_not_call_set_default_for_an_absent_target() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let journal = butterpollo_media_policy::audio_defaults::MicrophoneDefaults::new(
        roles_of("{usb-mic}"),
        "{steam-mic}".into(),
        None,
    );
    butterpollo_session::state::write_json(&microphone_path(dir.path()), &Some(&journal))?;

    let steam_mic = Endpoint {
        default: true,
        ..endpoint(
            "{steam-mic}",
            "Microphone (Steam Streaming Microphone)",
            "Microphone",
            "Steam Streaming Microphone",
        )
    };
    let current = Mutex::new(roles_of("{steam-mic}"));
    let set_calls = std::sync::atomic::AtomicUsize::new(0);

    let (res, called) = restore_microphone_with_endpoints(
        dir.path(),
        std::slice::from_ref(&steam_mic),
        || Ok(current.lock().unwrap().clone()),
        |_id, _role| {
            set_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        },
    );
    let err = res.unwrap_err();
    assert!(
        format!("{err:#}").contains("still waiting for its device"),
        "{err:#}"
    );
    assert!(!called);
    assert_eq!(set_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(microphone_pending(dir.path())?.is_some());

    // Once the USB mic returns to the active capture endpoints, restore runs and clears the journal.
    let active = vec![
        steam_mic,
        endpoint("{usb-mic}", "Microphone (USB)", "Microphone", "USB Audio"),
    ];
    let (res, called) = restore_microphone_with_endpoints(
        dir.path(),
        &active,
        || Ok(current.lock().unwrap().clone()),
        |id, role| {
            set_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let index = ROLES.iter().position(|r| *r == role).unwrap();
            current.lock().unwrap()[index] = Some(id.to_owned());
            Ok(())
        },
    );
    res?;
    assert!(called);
    assert_eq!(set_calls.load(std::sync::atomic::Ordering::SeqCst), 3);
    assert!(microphone_pending(dir.path())?.is_none());
    assert_eq!(*current.lock().unwrap(), roles_of("{usb-mic}"));
    Ok(())
}

#[test]
fn restore_skips_noop_format_and_clears_journal_format_on_partial_failure() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let all = vec![
        endpoint("{usb-headset}", "Headset (USB)", "Headset", "USB Audio"),
        user_sink_endpoint("{vb-cable}"),
    ];
    let stereo_48k = virtual_format(2, Sample::Pcm24In32, false);
    let journal = playback_journal(
        roles_of("{usb-headset}"),
        "{vb-cable}",
        Some(format_change(
            "{vb-cable}",
            stereo_48k.clone(),
            stereo_48k.clone(),
        )),
    );
    save(dir.path(), &journal)?;

    let backend = format_backend(
        roles_of("{vb-cable}"),
        Default::default(),
        &["{usb-headset}"],
        &[],
        stereo_48k,
        false,
    );

    // Attempt 1: default restore fails with Element not found, but format is
    // already equal to `before` (before == applied) -> must skip `set_format`
    // and persist `journal.format = None` so retries never poke the endpoint.
    let err = restore_with(dir.path(), &all, false, &backend).unwrap_err();
    assert!(
        err.to_string()
            .contains("restoring the previous audio endpoint")
    );
    assert!(
        backend.set_format_calls.lock().unwrap().is_empty(),
        "no-op format restore must not call set_format"
    );
    assert_eq!(
        backend
            .format_reads
            .load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    let persisted: Journal = serde_json::from_slice(&std::fs::read(path(dir.path()))?)?;
    assert!(
        persisted.format.is_none(),
        "journal.format must be cleared on disk even when default restore fails"
    );
    assert_eq!(persisted.applied, "{vb-cable}");
    assert_eq!(persisted.before, journal.before);

    // Attempt 2: journal.format is already None -> does not even query format.
    assert!(restore_with(dir.path(), &all, false, &backend).is_err());
    assert!(backend.set_format_calls.lock().unwrap().is_empty());
    assert_eq!(
        backend
            .format_reads
            .load(std::sync::atomic::Ordering::SeqCst),
        1
    );

    // USB headset returns -> restores defaults and clears journal completely.
    backend.missing.lock().unwrap().clear();
    restore_with(dir.path(), &all, false, &backend)?;
    assert!(!has_pending_playback(dir.path()));
    assert!(backend.set_format_calls.lock().unwrap().is_empty());
    Ok(())
}

#[test]
fn restore_persists_cleared_format_after_successful_set_format_and_keeps_on_set_format_error()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let all = vec![
        Endpoint {
            default: true,
            ..endpoint("{hdmi-tv}", "LG TV", "LG TV", "AMD HDMI")
        },
        user_sink_endpoint("{vb-cable}"),
        endpoint(
            "{steam-mic}",
            "Microphone (Steam Streaming Microphone)",
            "Microphone",
            "Steam Streaming Microphone",
        ),
        endpoint("{usb-mic}", "USB Mic", "Microphone", "USB Audio"),
    ];
    let stereo = virtual_format(2, Sample::Pcm16, false);
    let surround = virtual_format(6, Sample::Float32, false);
    let journal = Journal {
        capture_before: roles_of("{usb-mic}"),
        ..playback_journal(
            roles_of("{hdmi-tv}"),
            "{vb-cable}",
            Some(format_change(
                "{vb-cable}",
                stereo.clone(),
                surround.clone(),
            )),
        )
    };
    save(dir.path(), &journal)?;

    // Playback defaults have already left `{vb-cable}`, while recording default
    // `{usb-mic}` is missing so restore still fails partially.
    let backend = format_backend(
        roles_of("{hdmi-tv}"),
        roles_of("{steam-mic}"),
        &["{usb-mic}"],
        &[],
        surround,
        true,
    );

    // Attempt 1: set_format itself fails -> journal.format stays pending for retry.
    assert!(restore_with(dir.path(), &all, false, &backend).is_err());
    assert_eq!(backend.set_format_calls.lock().unwrap().len(), 1);
    let persisted: Journal = serde_json::from_slice(&std::fs::read(path(dir.path()))?)?;
    assert!(
        persisted.format.is_some(),
        "failed set_format must keep journal.format pending"
    );

    // Attempt 2: set_format succeeds while recording default is still missing ->
    // format is restored once and cleared on disk so later retries never touch it.
    *backend.fail_set_format.lock().unwrap() = false;
    assert!(restore_with(dir.path(), &all, false, &backend).is_err());
    assert_eq!(backend.set_format_calls.lock().unwrap().len(), 2);
    assert_eq!(*backend.current_format.lock().unwrap(), stereo);
    let persisted: Journal = serde_json::from_slice(&std::fs::read(path(dir.path()))?)?;
    assert!(
        persisted.format.is_none(),
        "succeeded set_format must clear journal.format on disk despite partial failure"
    );

    // Attempt 3: still missing recording device -> set_format is NOT called again.
    assert!(restore_with(dir.path(), &all, false, &backend).is_err());
    assert_eq!(backend.set_format_calls.lock().unwrap().len(), 2);
    Ok(())
}

#[test]
fn restore_retains_mix_format_on_host_owned_virtual_sink_to_avoid_teardown_stall() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let all = vec![
        endpoint("{hdmi-tv}", "LG TV", "LG TV", "AMD HDMI"),
        steam_endpoint("{steam}"),
    ];
    let stereo_44k = {
        let mut bytes = virtual_format(2, Sample::Pcm16, false);
        bytes[4..8].copy_from_slice(&44_100u32.to_le_bytes());
        bytes
    };
    let surround_48k = virtual_format(6, Sample::Float32, false);
    let journal = playback_journal(
        roles_of("{hdmi-tv}"),
        "{steam}",
        Some(format_change("{steam}", stereo_44k, surround_48k.clone())),
    );
    save(dir.path(), &journal)?;

    let backend = format_backend(
        roles_of("{steam}"),
        Default::default(),
        &[],
        &[],
        surround_48k.clone(),
        false,
    );

    // Restoring defaults back to HDMI TV must leave Steam Streaming Speakers in
    // its 48 kHz format with zero `format()` / `set_format()` calls and clear the journal.
    restore_with(dir.path(), &all, false, &backend)?;
    assert!(backend.set_format_calls.lock().unwrap().is_empty());
    assert_eq!(
        backend
            .format_reads
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    assert_eq!(*backend.current_format.lock().unwrap(), surround_48k);
    assert!(!has_pending_playback(dir.path()));

    // Next stream launch sees the retained 48 kHz format and hits the <1 ms fast path.
    assert!(is_usable_virtual_format(&surround_48k, 6));
    Ok(())
}

#[test]
fn restore_defers_format_change_while_non_virtual_sink_remains_active_default() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let all = vec![
        endpoint("{hdmi-tv}", "LG TV", "LG TV", "AMD HDMI"),
        endpoint("{headset}", "USB Headset", "Headset", "USB Audio"),
        user_sink_endpoint("{vb-cable}"),
    ];
    let stereo = virtual_format(2, Sample::Pcm16, false);
    let surround = virtual_format(6, Sample::Float32, false);
    let journal = playback_journal(
        [
            Some("{hdmi-tv}".into()),
            Some("{hdmi-tv}".into()),
            Some("{headset}".into()),
        ],
        "{vb-cable}",
        Some(format_change(
            "{vb-cable}",
            stereo.clone(),
            surround.clone(),
        )),
    );
    save(dir.path(), &journal)?;

    // Attempt 1: HDMI TV is unplugged (Windows silently keeps Console/Multimedia
    // on `{vb-cable}` while Communications restores to `{headset}`). Because `{vb-cable}`
    // is still an active default playback role, `set_format` MUST NOT be called
    // and `journal.format` MUST stay pending on disk (#226).
    let backend = format_backend(
        roles_of("{vb-cable}"),
        Default::default(),
        &[],
        &["{hdmi-tv}"],
        surround.clone(),
        false,
    );

    let err = restore_with(dir.path(), &all, false, &backend).unwrap_err();
    assert!(
        err.to_string().contains("kept the host audio endpoint"),
        "{err:#}"
    );
    assert!(
        backend.set_format_calls.lock().unwrap().is_empty(),
        "must not call set_format while format.id is still an active default"
    );
    assert_eq!(*backend.current_format.lock().unwrap(), surround);
    let persisted: Journal = serde_json::from_slice(&std::fs::read(path(dir.path()))?)?;
    assert!(
        persisted.format.is_some(),
        "journal.format must remain pending until defaults leave format.id"
    );
    assert_eq!(persisted.format.as_ref().unwrap().before, stereo);

    // Attempt 2: HDMI TV returns and all playback roles leave `{vb-cable}` ->
    // `set_format` restores stereo once and the journal clears completely.
    backend.unplugged.lock().unwrap().clear();
    restore_with(dir.path(), &all, false, &backend)?;
    assert_eq!(
        *backend.set_format_calls.lock().unwrap(),
        vec![("{vb-cable}".to_owned(), stereo.clone())]
    );
    assert_eq!(*backend.current_format.lock().unwrap(), stereo);
    assert!(!has_pending_playback(dir.path()));

    // Edge case 1: no saved physical defaults (`before` empty, e.g. headless PC or
    // custom virtual sink that was already default) -> no playback default restore failed,
    // so format restore runs immediately and the journal clears instead of leaking forever.
    let headless_journal = playback_journal(
        Default::default(),
        "{vb-cable}",
        Some(format_change(
            "{vb-cable}",
            stereo.clone(),
            surround.clone(),
        )),
    );
    save(dir.path(), &headless_journal)?;
    *backend.playback.lock().unwrap() = roles_of("{vb-cable}");
    *backend.current_format.lock().unwrap() = surround.clone();
    backend.set_format_calls.lock().unwrap().clear();

    restore_with(dir.path(), &all, false, &backend)?;
    assert_eq!(
        *backend.set_format_calls.lock().unwrap(),
        vec![("{vb-cable}".to_owned(), stereo.clone())]
    );
    assert_eq!(*backend.current_format.lock().unwrap(), stereo);
    assert!(!has_pending_playback(dir.path()));

    // Edge case 2: Console/Multimedia restore cleanly while Communications had no prior
    // default (`None`) -> Communications stays on `{vb-cable}`, no playback restore failed,
    // so format restore completes and the journal clears cleanly.
    let partial_journal = playback_journal(
        [Some("{hdmi-tv}".into()), Some("{hdmi-tv}".into()), None],
        "{vb-cable}",
        Some(format_change(
            "{vb-cable}",
            stereo.clone(),
            surround.clone(),
        )),
    );
    save(dir.path(), &partial_journal)?;
    *backend.playback.lock().unwrap() = roles_of("{vb-cable}");
    *backend.current_format.lock().unwrap() = surround.clone();
    backend.set_format_calls.lock().unwrap().clear();

    restore_with(dir.path(), &all, false, &backend)?;
    assert_eq!(
        *backend.set_format_calls.lock().unwrap(),
        vec![("{vb-cable}".to_owned(), stereo.clone())]
    );
    assert_eq!(*backend.current_format.lock().unwrap(), stereo);
    assert!(!has_pending_playback(dir.path()));
    Ok(())
}

#[test]
fn clear_pending_capture_before_preserves_playback_and_format_journal() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // Missing journal is a clean no-op.
    clear_pending_capture_before(dir.path())?;

    let journal = Journal {
        capture_before: [Some("{mic}".into()), Some("{mic}".into()), None],
        ..playback_journal(
            [Some("{speakers}".into()), None, None],
            "{virtual}",
            Some(format_change("{virtual}", vec![1, 2], vec![3, 4])),
        )
    };
    save(dir.path(), &journal)?;
    clear_pending_capture_before(dir.path())?;
    let updated = pending(dir.path()).expect("playback journal remains pending");
    assert_eq!(updated.before, journal.before);
    assert_eq!(updated.applied, journal.applied);
    assert_eq!(
        updated
            .format
            .as_ref()
            .map(|f| (&f.id, &f.before, &f.applied)),
        journal
            .format
            .as_ref()
            .map(|f| (&f.id, &f.before, &f.applied))
    );
    assert_eq!(updated.capture_before, [None, None, None]);
    Ok(())
}

#[test]
fn restore_redisables_temporarily_reenabled_virtual_sink_after_defaults_leave_it() -> Result<()> {
    struct VisibilityRestoreBackend {
        playback: Mutex<[Option<String>; 3]>,
        unplugged: Mutex<Vec<String>>,
        visibility_calls: Mutex<Vec<(String, bool)>>,
    }
    impl RestoreBackend for VisibilityRestoreBackend {
        fn defaults_for(&self, flow: EDataFlow) -> Result<[Option<String>; 3]> {
            Ok(if flow == eRender {
                self.playback.lock().unwrap().clone()
            } else {
                Default::default()
            })
        }
        fn set_default(&self, id: &str, role: ERole) -> Result<()> {
            if self.unplugged.lock().unwrap().iter().any(|u| u == id) {
                return Ok(());
            }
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
    }

    let dir = tempfile::tempdir()?;
    let all = vec![
        endpoint(
            "{speakers}",
            "Haut-parleurs (High Definition Audio Device)",
            "Haut-parleurs",
            "High Definition Audio Device",
        ),
        steam_endpoint("{steam}"),
    ];
    let journal = Journal {
        reenabled_endpoint: Some("{steam}".into()),
        ..playback_journal(roles_of("{speakers}"), "{steam}", None)
    };
    save(dir.path(), &journal)?;

    // 1. While physical speakers are offline, playback defaults remain on `{steam}`:
    // re-disabling `{steam}` MUST be deferred so Windows keeps a working default (#322).
    let backend = VisibilityRestoreBackend {
        playback: Mutex::new(roles_of("{steam}")),
        unplugged: Mutex::new(vec!["{speakers}".into()]),
        visibility_calls: Mutex::new(Vec::new()),
    };
    assert!(restore_with(dir.path(), &all, false, &backend).is_err());
    assert!(backend.visibility_calls.lock().unwrap().is_empty());
    let persisted = pending(dir.path()).expect("journal must remain pending");
    assert_eq!(persisted.reenabled_endpoint.as_deref(), Some("{steam}"));

    // 2. Once physical speakers return and defaults move back off `{steam}`,
    // `{steam}` is re-disabled (set_visibility(false)) and the journal clears cleanly.
    backend.unplugged.lock().unwrap().clear();
    restore_with(dir.path(), &all, false, &backend)?;
    assert_eq!(
        *backend.visibility_calls.lock().unwrap(),
        vec![("{steam}".to_owned(), false)]
    );
    assert!(!has_pending_playback(dir.path()));
    Ok(())
}

#[test]
fn usb_microphone_crash_restores_fallback_but_keeps_observed_choice() -> Result<()> {
    for during_attach in [true, false] {
        let dir = tempfile::tempdir()?;
        let mut journal = butterpollo_media_policy::audio_defaults::MicrophoneDefaults::new(
            roles_of("original"),
            String::new(),
            None,
        );
        journal.temporary = true;
        if !during_attach {
            journal.applied = "temporary".into();
            let mut observed = roles_of("temporary");
            observed[2] = Some("other".into());
            assert!(journal.observe_selection(&observed));
        }
        butterpollo_session::state::write_json(&microphone_path(dir.path()), &Some(&journal))?;
        let current = Mutex::new(roles_of("other"));
        let active = [
            endpoint("original", "Original", "Microphone", "Original"),
            endpoint("other", "Other", "Microphone", "Other"),
        ];
        let (result, called) = restore_microphone_with_endpoints(
            dir.path(),
            &active,
            || Ok(current.lock().unwrap().clone()),
            |id, role| {
                let index = ROLES.iter().position(|r| *r == role).unwrap();
                current.lock().unwrap()[index] = Some(id.to_owned());
                Ok(())
            },
        );
        result?;
        assert!(called);
        let mut expected = roles_of("original");
        if !during_attach {
            expected[2] = Some("other".into());
        }
        assert_eq!(*current.lock().unwrap(), expected);
        assert!(microphone_pending(dir.path())?.is_none());
    }
    Ok(())
}

#[test]
fn usb_microphone_partial_recovery_only_retries_unfinished_roles() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut journal = butterpollo_media_policy::audio_defaults::MicrophoneDefaults::new(
        roles_of("original"),
        "temporary".into(),
        None,
    );
    journal.temporary = true;
    butterpollo_session::state::write_json(&microphone_path(dir.path()), &Some(&journal))?;
    let current = Mutex::new(roles_of("fallback"));
    let active = [endpoint("original", "Original", "Microphone", "Original")];
    let (result, called) = restore_microphone_with_endpoints(
        dir.path(),
        &active,
        || Ok(current.lock().unwrap().clone()),
        |id, role| {
            let index = ROLES.iter().position(|r| *r == role).unwrap();
            if index != 2 {
                current.lock().unwrap()[index] = Some(id.to_owned());
            }
            Ok(())
        },
    );
    assert!(called && result.is_err());
    assert_eq!(
        microphone_pending(dir.path())?.unwrap().before,
        [None, None, Some("original".into())]
    );
    Ok(())
}

#[test]
fn second_usb_microphone_forward_keeps_the_absent_original_until_release() -> Result<()> {
    use butterpollo_media_policy::audio_defaults::MicrophoneDefaults;
    let dir = tempfile::tempdir()?;
    let mut first = MicrophoneDefaults::new(roles_of("original"), "usb".into(), None);
    first.temporary = true;
    let mut observed = roles_of("usb");
    observed[2] = Some("chosen".into());
    assert!(first.observe_selection(&observed));
    butterpollo_session::state::write_json(&microphone_path(dir.path()), &Some(&first))?;

    // Both USB and the original have gone. Windows chose a fallback.
    let mut fallback = roles_of("fallback");
    fallback[2] = Some("chosen".into());
    let active = [
        endpoint("fallback", "Fallback", "Microphone", "Fallback"),
        endpoint("chosen", "Chosen", "Microphone", "Chosen"),
    ];
    let (result, called) = restore_microphone_with_endpoints(
        dir.path(),
        &active,
        || Ok(fallback.clone()),
        |_, _| unreachable!(),
    );
    assert!(result.is_err() && !called);

    let pending = microphone_pending(dir.path())?;
    let mut second = MicrophoneDefaults::new(fallback, String::new(), pending.as_ref());
    second.temporary = true;
    second.applied = "usb".into();
    butterpollo_session::state::write_json(&microphone_path(dir.path()), &Some(&second))?;
    let current = Mutex::new(roles_of("usb"));
    let mut returned = active.to_vec();
    returned.push(endpoint("original", "Original", "Microphone", "Original"));
    returned.push(endpoint("usb", "USB", "Microphone", "Rubylight Microphone"));
    let (result, _) = restore_microphone_with_endpoints(
        dir.path(),
        &returned,
        || Ok(current.lock().unwrap().clone()),
        |id, role| {
            let index = ROLES.iter().position(|r| *r == role).unwrap();
            current.lock().unwrap()[index] = Some(id.to_owned());
            Ok(())
        },
    );
    result?;
    let mut expected = roles_of("original");
    expected[2] = Some("chosen".into());
    assert_eq!(*current.lock().unwrap(), expected);
    assert!(microphone_pending(dir.path())?.is_none());
    Ok(())
}

#[test]
fn speakers_corrupt_or_host_only_recovery_waits_for_real_playback() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let backend = fake_backend(roles_of("steam"), &[]);
    for bytes in [
        serde_json::to_vec(&playback_journal(roles_of("steam"), "steam", None))?,
        b"{".to_vec(),
    ] {
        std::fs::write(path(dir.path()), bytes)?;
        assert!(has_pending_playback(dir.path()));
        assert!(restore_with(dir.path(), &[steam_endpoint("steam")], false, &backend).is_err());
        assert!(has_pending_playback(dir.path()));
    }
    Ok(())
}

fn windows_speakers() -> (Vec<Endpoint>, FakeRestoreBackend) {
    let all = vec![
        steam_endpoint("steam"),
        user_sink_endpoint("cable"),
        endpoint("pc", "PC", "Speakers", "Audio"),
        endpoint("new", "Renamed", "Headset", "2- USB"),
        endpoint("mic", "Speakers", "Speakers", "Steam Streaming Microphone"),
        endpoint("pad", "Speakers", "Speakers", "Wireless Controller"),
    ];
    let mut backend = fake_backend(roles_of("steam"), &[]);
    backend.outputs = Some(journal::replacement::Outputs::from_active(
        &all,
        |id| id != "cable",
        |id, role| {
            (
                match id {
                    "pc" => [7, 5, 1][role],
                    "new" => [1, 2, 8][role],
                    _ => 999,
                },
                [0; 7],
            )
        },
    ));
    (all, backend)
}

fn after_grace(dir: &Path) -> Result<()> {
    let mut saved = pending(dir).context("still waiting")?;
    assert!(saved.replacement.missing_since.iter().all(Option::is_some));
    saved.replacement.missing_since = [Some(std::time::UNIX_EPOCH); 3];
    save(dir, &saved)
}

#[test]
fn speakers_wait_for_a_sleeping_output_then_prefer_its_new_id_over_windows_levels() -> Result<()> {
    let (all, backend) = windows_speakers();
    let dir = tempfile::tempdir()?;
    let old = endpoint("old", "Old name", "Headset", "USB");
    let mut saved = playback_journal(roles_of("old"), "steam", None);
    saved.replacement.speakers =
        journal::replacement::remember(&saved.before, std::slice::from_ref(&old), &[]);
    save(dir.path(), &saved)?;
    assert!(restore_with(dir.path(), &all, false, &backend).is_err());
    assert_eq!(backend.defaults_for(eRender)?, roles_of("steam"));
    after_grace(dir.path())?;
    // The old Windows registration survives the port change, but only
    // active endpoints count after grace.
    restore_with(dir.path(), &all, false, &backend)?;
    assert_eq!(backend.defaults_for(eRender)?, roles_of("new"));
    assert!(!has_pending_playback(dir.path()));
    Ok(())
}

#[test]
fn speakers_lost_or_damaged_baseline_uses_windows_roles_and_never_virtual_outputs() -> Result<()> {
    for bytes in [
        serde_json::to_vec(&playback_journal(roles_of("gone"), "steam", None))?,
        serde_json::to_vec(&playback_journal(roles_of("steam"), "steam", None))?,
        b"{truncated".to_vec(),
    ] {
        let (all, backend) = windows_speakers();
        let dir = tempfile::tempdir()?;
        std::fs::write(path(dir.path()), bytes)?;
        assert!(restore_with(dir.path(), &all, false, &backend).is_err());
        assert_eq!(backend.defaults_for(eRender)?, roles_of("steam"));
        after_grace(dir.path())?;
        restore_with(dir.path(), &all, false, &backend)?;
        assert_eq!(
            backend.defaults_for(eRender)?,
            ["pc", "pc", "new"].map(|s| Some(s.into()))
        );
        assert!(!has_pending_playback(dir.path()));
    }
    Ok(())
}

#[test]
fn speakers_startup_repairs_only_once_and_only_steam_roles() -> Result<()> {
    let (all, backend) = windows_speakers();
    for initial in ["steam", "pc", "cable"] {
        let dir = tempfile::tempdir()?;
        let mut current = roles_of(initial);
        current[1] = Some("cable".into());
        *backend.playback.lock().unwrap() = current.clone();
        assert_eq!(
            journal::check_startup(dir.path(), &current, &all)?,
            initial == "steam"
        );
        restore_with(dir.path(), &all, false, &backend)?;
        if initial == "steam" {
            current = ["pc", "cable", "new"].map(|s| Some(s.into()));
        }
        assert_eq!(backend.defaults_for(eRender)?, current);
        assert!(!has_pending_playback(dir.path()));
        // A later deliberate selection survives another startup.
        assert!(!journal::check_startup(
            dir.path(),
            &roles_of("steam"),
            &all
        )?);
        assert!(!has_pending_playback(dir.path()));
    }
    Ok(())
}

#[test]
fn speakers_repair_survives_an_empty_inventory_and_an_intervening_stream() -> Result<()> {
    for bytes in [
        serde_json::to_vec(&playback_journal(roles_of("steam"), "steam", None))?,
        b"{truncated".to_vec(),
    ] {
        let (all, backend) = windows_speakers();
        let dir = tempfile::tempdir()?;
        std::fs::write(path(dir.path()), bytes)?;
        assert!(restore_with(dir.path(), &[], false, &backend).is_err());
        let prior = pending(dir.path()).context("waiting for endpoint enumeration")?;
        let before = snapshot_defaults(roles_of("steam"), Some(&prior), &all, None);
        assert!(before.iter().all(Option::is_none));
        let mut stream = playback_journal(before, "steam", None);
        stream.replacement = journal::replacement::Replacement::for_stream(
            Some(&prior),
            false,
            &stream.before,
            vec![],
            &all,
        );
        save(dir.path(), &stream)?;
        assert!(restore_with(dir.path(), &all, false, &backend).is_err());
        after_grace(dir.path())?;
        restore_with(dir.path(), &all, false, &backend)?;
        assert_eq!(
            backend.defaults_for(eRender)?,
            ["pc", "pc", "new"].map(|s| Some(s.into()))
        );
    }
    Ok(())
}

#[test]
fn a_pending_role_never_reclaims_a_restored_role_or_a_manual_choice() -> Result<()> {
    let (all, backend) = windows_speakers();
    let dir = tempfile::tempdir()?;
    let mut saved = playback_journal(roles_of("pc"), "steam", None);
    saved.before[2] = Some("gone".into());
    saved.replaced[0] = Some("new".into());
    saved.replaced[1] = Some("new".into());
    save(dir.path(), &saved)?;
    backend.playback.lock().unwrap()[1] = Some("cable".into());
    assert!(restore_with(dir.path(), &all, false, &backend).is_err());
    let saved = pending(dir.path()).unwrap();
    assert_eq!(saved.before, [None, None, Some("gone".into())]);
    assert!(saved.replaced.iter().all(Option::is_none));
    let later = ["steam", "pad", "pad"].map(|s| Some(s.into()));
    *backend.playback.lock().unwrap() = later.clone();
    restore_with(dir.path(), &all, false, &backend)?;
    assert_eq!(backend.defaults_for(eRender)?, later);
    assert!(!has_pending_playback(dir.path()));
    Ok(())
}

#[test]
fn startup_without_audio_does_not_consume_the_only_repair() -> Result<()> {
    let (all, _) = windows_speakers();
    let dir = tempfile::tempdir()?;
    let steam = roles_of("steam");
    assert!(!journal::check_startup(dir.path(), &steam, &[])?);
    assert!(!journal::check_startup(
        dir.path(),
        &Default::default(),
        &all
    )?);
    assert!(!path(dir.path()).exists());
    assert!(journal::check_startup(dir.path(), &steam, &all)?);
    Ok(())
}

#[test]
fn future_deadlines_restart_at_most_one_grace_period_and_restore_a_missing_role() -> Result<()> {
    use std::time::SystemTime;
    let (all, backend) = windows_speakers();
    let dir = tempfile::tempdir()?;
    let mut saved = playback_journal(roles_of("gone"), "steam", None);
    let future = Some(SystemTime::now() + Duration::from_secs(86400));
    saved.install_until = future;
    saved.replacement.missing_since = [future; 3];
    backend.playback.lock().unwrap()[1] = None;
    save(dir.path(), &saved)?;
    assert!(restore_with(dir.path(), &all, false, &backend).is_err());
    let mut saved = pending(dir.path()).unwrap();
    let now = SystemTime::now();
    assert!(saved.install_until.unwrap() <= now + STEAM_ENDPOINT_WAIT);
    assert!(
        saved
            .replacement
            .missing_since
            .iter()
            .all(|t| t.is_some_and(|t| t <= now))
    );
    saved.install_until = None;
    save(dir.path(), &saved)?;
    after_grace(dir.path())?;
    restore_with(dir.path(), &all, false, &backend)?;
    assert_eq!(
        backend.defaults_for(eRender)?,
        ["pc", "pc", "new"].map(|s| Some(s.into()))
    );
    Ok(())
}

#[test]
fn launch_ends_migration_and_only_reclaims_a_custom_sink_we_applied() -> Result<()> {
    let (all, backend) = windows_speakers();
    let dir = tempfile::tempdir()?;
    assert!(journal::check_startup(
        dir.path(),
        &roles_of("steam"),
        &all
    )?);
    let prior = pending(dir.path()).unwrap();
    for before in [roles_of("gone"), Default::default()] {
        let mut saved = playback_journal(before, "cable", None);
        saved.replacement = journal::replacement::Replacement::for_stream(
            Some(&prior),
            false,
            &saved.before,
            vec![],
            &all,
        );
        assert!(!saved.replacement.migration);
        assert_eq!(saved.replacement.repair, saved.before[0].is_none());
        if saved.before[0].is_some() {
            continue;
        }
        save(dir.path(), &saved)?;
        *backend.playback.lock().unwrap() = roles_of("cable");
        assert!(restore_with(dir.path(), &all, false, &backend).is_err());
        after_grace(dir.path())?;
        backend.playback.lock().unwrap()[1] = Some("new".into());
        restore_with(dir.path(), &all, false, &backend)?;
        assert_eq!(
            backend.defaults_for(eRender)?,
            ["pc", "new", "new"].map(|s| Some(s.into()))
        );
    }
    Ok(())
}

#[test]
fn equally_ranked_hardware_uses_the_most_recent_selection_for_each_role() -> Result<()> {
    let (all, mut backend) = windows_speakers();
    backend.outputs = Some(journal::replacement::Outputs::from_active(
        &all,
        |id| matches!(id, "pc" | "new"),
        |id, role| (1, [u16::from((id == "pc") == (role != 1)); 7]),
    ));
    let dir = tempfile::tempdir()?;
    save(
        dir.path(),
        &playback_journal(roles_of("old"), "steam", None),
    )?;
    assert!(restore_with(dir.path(), &all, false, &backend).is_err());
    after_grace(dir.path())?;
    restore_with(dir.path(), &all, false, &backend)?;
    assert_eq!(
        backend.defaults_for(eRender)?,
        ["pc", "new", "pc"].map(|s| Some(s.into()))
    );
    Ok(())
}

#[test]
fn setup_undoes_two_steam_promotions_inside_one_settling_window() -> Result<()> {
    let (all, backend) = windows_speakers();
    let dir = tempfile::tempdir()?;
    let mut saved = playback_journal(roles_of("pc"), "", None);
    saved.install_until = Some(std::time::SystemTime::now() + STEAM_ENDPOINT_WAIT);
    save(dir.path(), &saved)?;
    for _ in 0..2 {
        *backend.playback.lock().unwrap() = roles_of("steam");
        assert!(restore_with(dir.path(), &all, false, &backend).is_err());
        assert_eq!(backend.defaults_for(eRender)?, saved.before);
        assert_eq!(pending(dir.path()).unwrap().before, saved.before);
    }
    saved.install_until = Some(std::time::UNIX_EPOCH);
    save(dir.path(), &saved)?;
    restore_with(dir.path(), &all, false, &backend)?;
    assert!(!has_pending_playback(dir.path()));
    Ok(())
}

// The default changes while Windows is enumerating hardware for the fallback.
struct ChangedDuringLookup(FakeRestoreBackend, &'static str);

impl RestoreBackend for ChangedDuringLookup {
    fn outputs(&self) -> Result<journal::replacement::Outputs> {
        self.0.playback.lock().unwrap()[0] = Some(self.1.into());
        self.0.outputs()
    }
    fn defaults_for(&self, flow: EDataFlow) -> Result<[Option<String>; 3]> {
        self.0.defaults_for(flow)
    }
    fn set_default(&self, id: &str, role: ERole) -> Result<()> {
        self.0.set_default(id, role)
    }
    fn format(&self, _: &str) -> Result<Vec<u8>> {
        unreachable!()
    }
    fn set_format(&self, _: &str, _: &[u8]) -> Result<()> {
        unreachable!()
    }
}

fn fallback_recheck(initial: Option<&str>, live: &'static str, retry: bool) -> Result<()> {
    let (all, backend) = windows_speakers();
    let dir = tempfile::tempdir()?;
    let mut saved = playback_journal(roles_of("gone"), "steam", None);
    saved.replacement.missing_since = [Some(std::time::UNIX_EPOCH); 3];
    save(dir.path(), &saved)?;
    backend.playback.lock().unwrap()[0] = initial.map(str::to_owned);
    let changing = ChangedDuringLookup(backend, live);
    let result = restore_with(dir.path(), &all, false, &changing);
    if retry {
        assert!(result.is_err());
        let waiting = pending(dir.path()).unwrap();
        assert_eq!(waiting.before[0], saved.before[0]);
        assert!(!waiting.replacement.finished[0]);
        restore_with(dir.path(), &all, false, &changing.0)?;
    } else {
        result?;
    }
    let expected = if live == "new" { "new" } else { "pc" };
    assert_eq!(
        changing.defaults_for(eRender)?[0].as_deref(),
        Some(expected)
    );
    assert!(!has_pending_playback(dir.path()));
    Ok(())
}

#[test]
fn fallback_retries_a_vanished_default_that_became_steam() -> Result<()> {
    fallback_recheck(None, "steam", true)
}

#[test]
fn fallback_retries_a_change_to_another_host_endpoint() -> Result<()> {
    fallback_recheck(Some("steam"), "mic", true)
}

#[test]
fn fallback_ignores_id_case_but_respects_a_new_user_selection() -> Result<()> {
    fallback_recheck(Some("steam"), "STEAM", false)?;
    fallback_recheck(Some("steam"), "new", false)
}

#[test]
fn host_playback_interrupting_repair_keeps_the_players_headphones() -> Result<()> {
    let (all, backend) = windows_speakers();
    let dir = tempfile::tempdir()?;
    assert!(journal::check_startup(
        dir.path(),
        &roles_of("steam"),
        &all
    )?);
    let prior = pending(dir.path()).unwrap();
    let mut stream = playback_journal(Default::default(), "new", None);
    stream.replacement = journal::replacement::Replacement::for_stream(
        Some(&prior),
        true,
        &stream.before,
        vec![],
        &all,
    );
    stream.replacement.missing_since = [Some(std::time::UNIX_EPOCH); 3];
    save(dir.path(), &stream)?;
    *backend.playback.lock().unwrap() = roles_of("new");
    restore_with(dir.path(), &all, false, &backend)?;
    assert_eq!(backend.defaults_for(eRender)?, roles_of("new"));
    assert!(!has_pending_playback(dir.path()));
    Ok(())
}

#[test]
fn steam_only_repair_waits_for_hardware_then_restores_on_arrival() -> Result<()> {
    let (all, mut backend) = windows_speakers();
    let dir = tempfile::tempdir()?;
    let connected = backend.outputs.replace(Default::default());
    assert!(journal::check_startup(
        dir.path(),
        &roles_of("steam"),
        &all[..1]
    )?);
    let error = restore_with(dir.path(), &all[..1], false, &backend).unwrap_err();
    assert!(error.is::<journal::replacement::NoOutput>());
    assert!(has_pending_playback(dir.path()));
    backend.outputs = connected;
    restore_with(dir.path(), &all, false, &backend)?;
    assert_eq!(
        backend.defaults_for(eRender)?,
        ["pc", "pc", "new"].map(|s| Some(s.into()))
    );
    Ok(())
}
