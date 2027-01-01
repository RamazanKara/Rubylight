//! NVHTTP launch, resume and close. All preparation uses the reconnect harness doubles.
use super::*;
use std::sync::atomic::Ordering;

#[tokio::test]
async fn gamestream_access() {
    let f = host();
    for state in ["unpaired", "denied", "disabled"] {
        match state {
            "denied" => {
                f.client(0);
            }
            "disabled" => f.host.paired.write().unwrap().clients[0].enabled = false,
            _ => {}
        }
        for (name, path) in [
            ("launch", "/launch"),
            ("resume", "/resume"),
            ("paused", "/launch-paused?appid=42&rlPauseAndPlay=bad"),
            ("cancel", "/cancel"),
            ("target", TARGET),
            ("library", "/applist"),
        ] {
            get(&f, &format!("access/{name}-{state}"), path).await;
        }
    }
}

#[tokio::test]
async fn gamestream_launch_and_resume() {
    for (route, scheme, desktop) in [
        ("launch", "plain", true),
        ("launch", "encrypted", false),
        ("resume", "encrypted", true),
        ("resume", "plain", false),
    ] {
        let f = host();
        let client = f.client(u32::MAX);
        running(&f, &client.uuid, desktop);
        let corever = u8::from(scheme == "encrypted");
        let body = get(
            &f,
            &format!("{route}/{scheme}"),
            &format!("/{route}?appid=42&{KEY}&corever={corever}&mode=640x480x60"),
        )
        .await;
        assert!(body.contains("status_code=\"200\""), "{body}");
    }
}

#[tokio::test]
async fn gamestream_bad_requests() {
    let f = host();
    f.client(u32::MAX);
    for route in ["launch", "resume"] {
        for (name, query) in [
            ("missing-key", "appid=42"),
            ("bad-key", "rikey=nothex"),
            ("short-key", "rikey=00"),
            ("missing-key-id", "rikey=00112233445566778899aabbccddeeff"),
            (
                "bad-key-id",
                "rikey=00112233445566778899aabbccddeeff&rikeyid=abc",
            ),
            ("unexpected-pause", "appid=42&rlPauseAndPlay=bad"),
        ] {
            get(&f, &format!("{route}/{name}"), &format!("/{route}?{query}")).await;
        }
    }
    for (case, query) in [
        ("launch/unknown", "launch?appid=404"),
        ("resume/idle", "resume?appid=42"),
        ("resume/mic", "resume?input_only=1&rlMicOnly=1"),
        ("launch/mic", "launch?rlMicOnly=1"),
        ("launch/speakers", "launch?rlSpeakersOnly=1"),
        ("launch/input-off", "launch?input_only=1"),
        ("launch/terminate-idle", "launch?appid=2147483504"),
        ("launch/mic-action", "launch?appid=2147483504&rlMicOnly=1"),
        (
            "launch/speakers-action",
            "launch?appid=2147483504&rlSpeakersOnly=1",
        ),
        ("launch/disconnect-monitor", "launch?appid=2147483502"),
        ("launch/disconnect-input", "launch?appid=2147483503"),
        ("paused/no-token", "launch-paused?appid=42"),
        (
            "paused/bad-token",
            "launch-paused?appid=42&rlPauseAndPlay=bad",
        ),
        (
            "paused/stale",
            "launch-paused?appid=42&rlPauseAndPlay=01234567-89ab-4cde-8123-456789abcdef",
        ),
    ] {
        get(&f, case, &format!("/{query}&{KEY}")).await;
    }
    for (name, query) in [
        ("missing-key", ""),
        ("short-key", "&rikey=00"),
        (
            "bad-key-id",
            "&rikey=00112233445566778899aabbccddeeff&rikeyid=abc",
        ),
        ("confirm", "&rlConfirmReplace=1"),
    ] {
        get(
            &f,
            &format!("paused/{name}"),
            &format!("/launch-paused?appid=42&rlPauseAndPlay={GENERATION}{query}"),
        )
        .await;
    }
    f.host
        .config
        .write()
        .unwrap()
        .values
        .insert("enable_remote_monitor".into(), "false".into());
    get(
        &f,
        "launch/monitor-off",
        &format!("/launch?remote_monitor=1&{KEY}"),
    )
    .await;
    f.host.paired.write().unwrap().clients[0].perm = 1 << 26;
    get(
        &f,
        "launch/speakers-permission",
        &format!("/launch?input_only=1&rlSpeakersOnly=1&{KEY}"),
    )
    .await;
}

#[tokio::test]
async fn gamestream_launch_options() {
    for (name, query) in [
        ("fec", "rlFecPercentage=256"),
        ("hdr", "rlHdrDynamic=invalid"),
        ("rate", "rlRateChange=invalid"),
        ("scale", "rlDisplayScale=13"),
    ] {
        let f = host();
        let client = f.client(u32::MAX);
        running(&f, &client.uuid, true);
        let xml = get(
            &f,
            &format!("launch/{name}"),
            &format!("/launch?appid=42&{KEY}&{query}"),
        )
        .await;
        assert!(!xml.contains("status_code=\"200\""), "{name}: {xml}");
    }
}

#[tokio::test]
async fn gamestream_unavailable() {
    for reason in [
        "installing",
        "disconnected",
        "encoder",
        "encryption",
        "preparation",
    ] {
        let f = host();
        let client = f.client(u32::MAX);
        running(&f, &client.uuid, false);
        let fake = f.host.reconnect_fixture().unwrap();
        match reason {
            "installing" => {
                *f.host.updates.lock().unwrap() = serde_json::json!({"phase":"installing"})
            }
            "disconnected" => fake.session_disconnected.store(true, Ordering::Release),
            "encoder" => f.host.codecs.store(0, Ordering::Release),
            "encryption" => {
                f.host
                    .config
                    .write()
                    .unwrap()
                    .values
                    .insert("lan_encryption_mode".into(), "2".into());
            }
            "preparation" => fake.fail_app_preparation.store(true, Ordering::Release),
            _ => unreachable!(),
        }
        for route in ["launch", "resume"] {
            let xml = get(
                &f,
                &format!("{route}/{reason}"),
                &format!("/{route}?appid=42&{KEY}"),
            )
            .await;
            assert!(!xml.contains("status_code=\"200\""), "{reason}: {xml}");
        }
    }
}

#[tokio::test]
async fn gamestream_ownership() {
    let f = host();
    let client = f.client(u32::MAX);
    get(&f, "cancel/idle", "/cancel").await;
    get(&f, "cancel/missing", "/cancel-game").await;
    get(&f, "cancel/malformed", "/cancel-game?target=42.stale.0").await;
    get(&f, "cancel/stale", TARGET).await;
    get(
        &f,
        "cancel/separate",
        &format!("{}.stream", TARGET.trim_end_matches(".0")),
    )
    .await;
    running(&f, "other", false);
    get(
        &f,
        "resume/different-game",
        &format!("/resume?appid=42&appuuid=old&{KEY}"),
    )
    .await;
    get(&f, "cancel/different-owner", TARGET).await;
    f.session(client.clone(), Role::InputOnly);
    get(&f, "cancel/protected", "/cancel").await;
    get(&f, "launch/remote-busy", "/launch?appid=2147483506").await;
    get(&f, "launch/terminate-confirm", "/launch?appid=2147483504").await;
    f.host.sessions.lock().unwrap().active.clear();
    f.host.current_app.lock().unwrap().as_mut().unwrap().owner = client.uuid.clone();
    get(&f, "cancel/target", TARGET).await;
    running(&f, &client.uuid, false);
    get(&f, "cancel/owner", "/cancel").await;
    running(&f, &client.uuid, false);
    get(&f, "launch/terminate", "/launch?appid=2147483504").await;
}

#[tokio::test]
async fn gamestream_background() {
    let f = host();
    f.client(u32::MAX);
    running(&f, "other", false);
    f.host
        .current_app
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .background = true;
    for state in ["mode-change", "background-owner"] {
        for route in ["launch", "resume"] {
            get(
                &f,
                &format!("{route}/{state}"),
                &format!("/{route}?appid=42&{KEY}"),
            )
            .await;
        }
        f.host.paired.write().unwrap().clients[0]
            .extra
            .insert("background_stream".into(), true.into());
    }
}

#[test]
fn gamestream_cancel_busy() {
    use butterpollo_stream::state::test_support::returns_while_locked;
    let f = host();
    f.client(u32::MAX);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    returns_while_locked(&f.host.current_app, || {
        rt.block_on(get(&f, "cancel/busy", "/cancel"))
    });
}

#[tokio::test]
async fn gamestream_fresh_and_paused() {
    // All three requests ask for a rate check. Only a fresh primary launch gets one.
    for case in ["fresh", "second", "paused"] {
        let f = host();
        let client = f.client(u32::MAX);
        let mut game = App::desktop();
        game.name = "Second".into();
        game.computed_id = Some(43);
        game.extra.insert("playnite-id".into(), "fixture".into());
        f.host.apps.write().unwrap().push(game);
        f.host
            .config
            .write()
            .unwrap()
            .values
            .insert("link_rate_adaptation".into(), "true".into());
        let offer = "rlAutoRateKbps=28284&rlAutoRateLink=1000&rlAutoRatePath=remote";
        let route = match case {
            "paused" => {
                running(&f, &client.uuid, false);
                f.host
                    .config
                    .write()
                    .unwrap()
                    .values
                    .insert("quick_suspend".into(), "manual".into());
                butterpollo_stream::quick_suspend::switch::seed_reconnect_pause(&f.host);
                format!("/launch-paused?rlPauseAndPlay={GENERATION}")
            }
            "second" => "/launch?rlSecondScreen=1".to_owned(),
            _ => "/launch?corever=1".to_owned(),
        };
        let request = format!("{route}&appid=43&{KEY}&{offer}");
        let xml = get(&f, &format!("new/{case}"), &request).await;
        assert!(xml.contains("status_code=\"200\""), "{case}: {xml}");
        assert_eq!(xml.contains("<autoRateCheck>"), case == "fresh");
        let target =
            rubylight_native_api::session::GameTarget::parse(field(&xml, "GameQuitTarget"))
                .unwrap();
        assert_eq!(target.app_id, 43);
        assert_eq!(
            target.generation,
            f.host
                .current_app
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .generation
        );
        if case == "paused" {
            get(&f, "paused/occupied", &format!("/launch?appid=42&{KEY}")).await;
        }
    }
}
