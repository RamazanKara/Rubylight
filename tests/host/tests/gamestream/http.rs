//! HTTP and HTTPS as seen at the GameStream router boundary, before transport framing.
use crate::snapshot::check;
use axum::{
    Extension,
    body::{Body, to_bytes},
    http::{Request, header},
    response::Response,
};
use butterpollo_gamestream::nvhttp::{router, test_support::Fixture};
use butterpollo_gamestream::reconnect_harness;
use butterpollo_session::{session::Role, state::App};
use butterpollo_stream::{process::RunningApp, tls::ConnectionEnd};
use std::{fmt::Write, sync::Arc, time::Instant};
use tower::ServiceExt;

#[path = "launch.rs"]
mod launch;
#[path = "pair.rs"]
mod pair;

const GENERATION: &str = "01234567-89ab-4cde-8123-456789abcdef";
const KEY: &str = "rikey=00112233445566778899aabbccddeeff&rikeyid=-1";
const TARGET: &str = "/cancel-game?target=42.01234567-89ab-4cde-8123-456789abcdef.0";

fn host() -> Fixture {
    // The certificate is returned verbatim by both pairing protocols. Pin its
    // input bytes even when Git checks out the existing test PEM with CRLF.
    let directory = Fixture::profile();
    let pem = directory.join("credentials/cacert.pem");
    let certificate = std::fs::read_to_string(&pem).unwrap();
    std::fs::write(&pem, certificate.replace("\r\n", "\n")).unwrap();
    let f = Fixture::load(directory);
    f.host
        .set_reconnect_fixture(Arc::new(reconnect_harness::Fixture::default()));
    f.host.paired.write().unwrap().unique_id = "TEST-HOST".into();
    let mut config = f.host.config.write().unwrap();
    config
        .values
        .insert("sunshine_name".into(), "PC <&>".into());
    config
        .values
        .insert("virtual_display_mode".into(), "per_client".into());
    drop(config);
    let mut desktop = App::desktop();
    desktop.computed_id = Some(42);
    desktop.extra.insert("uuid".into(), GENERATION.into());
    *f.host.apps.write().unwrap() = vec![desktop];
    f
}

fn running(f: &Fixture, owner: &str, desktop: bool) {
    // An imported game's metadata without a launch command. No external process.
    let mut app = f.host.apps.read().unwrap()[0].clone();
    if !desktop {
        app.name = "Game <&>".into();
        app.extra.insert("steam-id".into(), "42".into());
        f.host.apps.write().unwrap()[0] = app.clone();
    }
    let mut game = RunningApp::with_environment(&app, Default::default()).unwrap();
    assert_eq!(game.is_only_desktop(), desktop);
    game.owner = owner.into();
    game.generation = GENERATION.into();
    *f.host.current_app.lock().unwrap() = Some(game);
}

async fn send(f: &Fixture, tls: bool, path: &str, post: Option<&[u8]>) -> Response {
    let end = ConnectionEnd::default();
    let reply = router(f.gamestream.clone(), tls)
        .layer(Extension(f.connection(tls)))
        .layer(Extension(end.clone()))
        .oneshot(
            Request::builder()
                .method(if post.is_some() { "POST" } else { "GET" })
                .uri(path)
                .body(Body::from(post.unwrap_or_default().to_vec()))
                .unwrap(),
        )
        .await
        .unwrap();
    // End the synthetic connection before checking whether a spent token works again.
    end.finish(false);
    reply
}

// Only values that vary per run. A missing or differently named field still differs.
fn masked(text: &mut String, tag: &str, replacement: &str) {
    let Some((_, tail)) = text.split_once(&format!("<{tag}>")) else {
        return;
    };
    let (value, _) = tail.split_once(&format!("</{tag}>")).unwrap();
    let start = text.len() - tail.len();
    text.replace_range(start..start + value.len(), replacement);
}

fn field<'a>(body: &'a str, tag: &str) -> &'a str {
    reconnect_harness::xml(body, tag)
}

async fn record(case: &str, response: Response) -> String {
    let (parts, stream) = response.into_parts();
    let bytes = to_bytes(stream, 34 * 1024 * 1024).await.unwrap();
    let mut trace = format!("{}\n", parts.status);
    for (name, value) in &parts.headers {
        let value = value.to_str().unwrap();
        if name == header::CONTENT_LENGTH {
            assert_eq!(value, bytes.len().to_string(), "{case}");
        }
        writeln!(trace, "{name}: {value}").unwrap();
    }
    trace.push('\n');
    let body = match parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    {
        Some("application/octet-stream") if case == "probe/download" => {
            assert!(bytes.windows(2).any(|p| p[0] != p[1]));
            format!("[random: {} bytes]", bytes.len())
        }
        Some("application/octet-stream") if case == "probe/pyrowave" => {
            assert!(bytes.iter().all(|b| *b == 0xa5));
            format!("[a5 repeated {} times]", bytes.len())
        }
        Some("image/png" | "image/jpeg") => hex::encode(&bytes),
        _ => String::from_utf8(bytes.to_vec()).unwrap(),
    };
    let mut stable = body.clone();
    if case.starts_with("serverinfo/") {
        masked(&mut stable, "RustHostProfile", "[profile]");
        masked(&mut stable, "RustHostVersion", "[build]");
    } else if body.contains("<VirtualDisplayDriverReady>") {
        // Launch queries the installed driver, unlike the test-support discovery cache.
        assert!(matches!(
            field(&body, "VirtualDisplayDriverReady"),
            "true" | "false"
        ));
        masked(&mut stable, "VirtualDisplayDriverReady", "[driver]");
    }
    // A release number or driver's presence can change the length, checked above.
    if stable != body
        && let Some(len) = parts.headers.get(header::CONTENT_LENGTH)
    {
        trace = trace.replace(
            &format!("content-length: {}\n", len.to_str().unwrap()),
            "content-length: [body bytes]\n",
        );
    }
    for tag in ["SleepToken", "challengeresponse", "pairingsecret"] {
        if body.contains(&format!("<{tag}>")) {
            let value = field(&body, tag);
            assert!(
                value
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            );
            masked(&mut stable, tag, &format!("[{} hex digits]", value.len()));
        }
    }
    if case.starts_with("new/") && body.contains("<GameQuitTarget>") {
        let game = rubylight_native_api::session::GameTarget::parse(field(&body, "GameQuitTarget"))
            .unwrap();
        assert_eq!(
            uuid::Uuid::parse_str(&game.generation)
                .unwrap()
                .get_version_num(),
            4
        );
        stable = stable.replace(&game.generation, "[generation]");
        if body.contains("<autoRateCheck>") {
            let offer = rubylight_native_api::auto_rate_check::Offer::from_launch(field(
                &body,
                "autoRateCheck",
            ))
            .unwrap();
            stable = stable.replace(&offer.ticket, "[ticket]");
        }
    }
    if case == "pake/start" {
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        for key in ["session_id", "host_msg_hex", "host_confirm_hex"] {
            let value = json[key].as_str().unwrap();
            assert!(
                value
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            );
            stable = stable.replace(value, &format!("[{} hex digits]", value.len()));
        }
    }
    if stable.is_empty() {
        stable.push_str("[empty]");
    }
    // Line breaks between tags are for the fixture only. Escape actual whitespace first.
    trace.push_str(
        &stable
            .replace('\\', "\\\\")
            .replace('\r', "\\r")
            .replace('\n', "\\n")
            .replace("><", ">\n<"),
    );
    trace.push('\n');
    check(case, &trace);
    body
}

async fn get(f: &Fixture, case: &str, path: &str) -> String {
    record(case, send(f, true, path, None).await).await
}

#[tokio::test]
async fn gamestream_discovery() {
    for state in ["unpaired", "paired", "disabled", "game", "desktop", "guest"] {
        let f = host();
        if state != "unpaired" {
            let client = f.client(u32::MAX);
            match state {
                "disabled" => f.host.paired.write().unwrap().clients[0].enabled = false,
                "game" | "desktop" => running(&f, &client.uuid, state == "desktop"),
                "guest" => {
                    running(&f, "owner", false);
                    f.guest_stream(client);
                }
                _ => {}
            }
        }
        for (scheme, tls) in [("http", false), ("https", true)] {
            let c = f.connection(tls);
            // The paired view uses a fixed synthetic route, never the build PC's adapter.
            f.gamestream
                .serverinfo_cache
                .lock()
                .unwrap()
                .entries
                .insert(
                    Some((c.local.ip(), "127.0.0.1:0".parse().unwrap())),
                    (Instant::now(), ("02:00:00:00:00:01".into(), 1000, false)),
                );
            let body = record(
                &format!("serverinfo/{scheme}-{state}"),
                send(&f, tls, "/serverinfo", None).await,
            )
            .await;
            assert_eq!(
                field(&body, "RustHostVersion"),
                reconnect_harness::HOST_VERSION
            );
            assert_eq!(
                field(&body, "RustHostProfile"),
                butterpollo_session::migration::profile_id(&f.host.directory)
            );
        }
    }
}

#[tokio::test]
async fn gamestream_library() {
    let f = host();
    f.client(1 << 25);
    get(&f, "library/no-list", "/applist").await;
    get(&f, "library/no-art", "/appasset?appid=42").await;
    f.host.paired.write().unwrap().clients[0].perm = u32::MAX;
    get(&f, "library/desktop", "/applist").await;
    f.host
        .nucleus
        .use_pc(Arc::new(butterpollo_stream::nucleus::fake::Pc::installed()));
    let mut app = App::desktop();
    app.name = "Game <&> \"日本語\"".into();
    app.cmd = format!("\"{}\"", butterpollo_stream::nucleus::fake::EXE);
    f.host.apps.write().unwrap().push(app);
    get(&f, "library/coop", "/applist").await;
    get(&f, "library/missing", "/appasset?appid=42&AssetType=1").await;
    std::fs::write(f.host.directory.join("hero.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    f.host.apps.write().unwrap()[0]
        .extra
        .insert("hero-path".into(), "hero.png".into());
    for kind in [1, 3] {
        get(
            &f,
            &format!("library/hero-{kind}"),
            &format!("/appasset?appid=42&AssetType={kind}"),
        )
        .await;
    }
    std::fs::File::create(f.host.directory.join("box.png"))
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    get(&f, "library/too-large", "/appasset").await;
    for (name, bytes) in [
        ("png", b"\x89PNG\r\n\x1a\n".as_slice()),
        ("jpeg", b"\xff\xd8\xff\xd9"),
        ("invalid", b"wrong"),
    ] {
        std::fs::write(f.host.directory.join("box.png"), bytes).unwrap();
        get(&f, &format!("library/{name}"), "/appasset").await;
    }
}

#[tokio::test]
async fn gamestream_session_actions() {
    let _turn = butterpollo_gamestream::nvhttp::clipboard::TURN.lock().await;
    let f = host();
    let client = f.client(u32::MAX);
    let clip = "/actions/clipboard?type=text";
    get(&f, "clipboard/idle", clip).await;
    get(&f, "bitrate/idle", "/bitrate?bitrate=12345").await;
    f.session(client, Role::Stream);
    get(&f, "bitrate/invalid", "/bitrate?bitrate=0").await;
    get(&f, "bitrate/change", "/bitrate?bitrate=12345").await;
    get(&f, "bitrate/alias", "/bitrate?bitrate_kbps=2500000").await;
    get(&f, "clipboard/text", clip).await;
    get(&f, "clipboard/empty-png", "/actions/clipboard?type=png").await;
    for (case, data) in [("write", b"hello".as_slice()), ("invalid", b"\xff")] {
        record(
            &format!("clipboard/{case}"),
            send(&f, true, clip, Some(data)).await,
        )
        .await;
    }
    f.host.paired.write().unwrap().clients[0].perm = 0;
    get(&f, "clipboard/denied", clip).await;
    get(&f, "bitrate/denied", "/bitrate?bitrate=1000").await;
}

#[tokio::test]
async fn gamestream_bandwidth() {
    let f = host();
    let probe = "/bandwidth-probe?bytes=65536";
    let udp = "/pyrowave-udp-probe";
    get(&f, "probe/udp-denied", udp).await;
    get(&f, "probe/denied", probe).await;
    let client = f.client(u32::MAX);
    get(&f, "probe/udp-invalid", udp).await;
    get(&f, "probe/invalid", "/bandwidth-probe?bytes=1").await;
    get(&f, "probe/download", probe).await;
    get(&f, "probe/rate-limit", probe).await;
    get(&f, "probe/pyrowave", "/pyrowave-bandwidth-probe").await;
    f.session(client, Role::Stream);
    get(&f, "probe/busy", probe).await;
    get(
        &f,
        "probe/udp-busy",
        &format!(
            "{udp}?port=49000&kbps=10000&packetsize=1024&token=0123456789abcdef0123456789abcdef"
        ),
    )
    .await;
}

#[tokio::test]
async fn gamestream_power() {
    use butterpollo_session::power_action::SleepStates;
    use butterpollo_stream::power_action::FixedStates;
    let f = host();
    let caps = "/power-actions/v1";
    let sleep = "/power-actions/v1/sleep";
    f.host.power.set_backend(Arc::new(FixedStates(SleepStates {
        s3: true,
        ..Default::default()
    })));
    get(&f, "power/unpaired", caps).await;
    f.client(u32::MAX);
    get(&f, "power/no-permission", caps).await;
    get(&f, "power/wrong-method", sleep).await;
    f.host.paired.write().unwrap().clients[0]
        .extra
        .insert("allow_sleep".into(), true.into());
    let xml = get(&f, "power/allowed", caps).await;
    let url = format!("{sleep}?token={}", field(&xml, "SleepToken"));
    for (case, path) in [("missing", sleep), ("accepted", &url), ("spent", &url)] {
        if case == "spent" {
            // The blocking sleep worker holds the transition until it sees connection end.
            drop(f.host.launch_transition.lock().unwrap());
        }
        record(
            &format!("power/{case}"),
            send(&f, true, path, Some(&[])).await,
        )
        .await;
    }
}

#[tokio::test]
async fn gamestream_internet_play() {
    let f = host();
    // Discovery only. No public addresses, mappings or rendezvous service in this fixture.
    let path = "/internet-play/v1";
    get(&f, "internet/unknown", path).await;
    f.client(u32::MAX);
    f.host
        .config
        .write()
        .unwrap()
        .values
        .insert("address_family".into(), "ipv4".into());
    get(&f, "internet/paired", path).await;
}
