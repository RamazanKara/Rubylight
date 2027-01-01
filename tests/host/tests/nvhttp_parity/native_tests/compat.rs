//! The compatibility matrix of `docs/native-api.md`: stock Moonlight
//! and Nightjar 0.7.x know nothing of the native API, and their requests to
//! `/serverinfo`, `/applist` and `/cancel` behave as they did before it.
//! Both clients call exactly these endpoints (plus `/launch`, `/resume` and
//! `/appasset`, which `parity_tests` covers), so the tests below are the
//! host-side half of the matrix. The client-side half (a 2.6-style
//! `/serverinfo` without the field reads as "no native API") lives in
//! nightjar-core, which owns that parser.
use super::*;

/// The `NativeApiVersion` field of a `/serverinfo` answer, read the way a
/// client does: parsed XML, one element under the root.
fn native_api_version(xml: &str) -> String {
    let root = xmltree::Element::parse(xml.as_bytes()).unwrap();
    root.get_child("NativeApiVersion")
        .expect("the field is there")
        .get_text()
        .unwrap_or_default()
        .into_owned()
}

/// A `/serverinfo` answer with the one new field taken out: what a client
/// that predates the field would have received.
fn without_the_field(xml: &str) -> String {
    let start = xml.find("<NativeApiVersion>").unwrap();
    let end =
        start + xml[start..].find("</NativeApiVersion>").unwrap() + "</NativeApiVersion>".len();
    format!("{}{}", &xml[..start], &xml[end..])
}

/// `/serverinfo` through the real router, with the query string Moonlight and
/// Nightjar send.
async fn serverinfo_request(f: &Fixture, tls: bool) -> Reply {
    send(
        f,
        tls,
        &f.connection(tls),
        "GET",
        "/serverinfo?uniqueid=0123456789ABCDEF&uuid=7c4d0c5e-0a0e-4a39-8f1e-2d6f2a0e9b11",
        None,
        vec![],
    )
    .await
}

#[tokio::test]
async fn serverinfo_over_plain_http_and_unpaired_is_version_0_with_every_stock_field() {
    let f = Fixture::new();
    for tls in [false, true] {
        let reply = serverinfo_request(&f, tls).await;
        assert_eq!(reply.status, StatusCode::OK);
        let xml = reply.text();
        assert_eq!(native_api_version(&xml), "0", "tls: {tls}");
        // Everything a stock client reads is still there, and the answer is
        // the pre-native-API one apart from the one field.
        let root = xmltree::Element::parse(xml.as_bytes()).unwrap();
        assert_eq!(root.attributes["status_code"], "200");
        for name in [
            "hostname",
            "appversion",
            "GfeVersion",
            "uniqueid",
            "HttpsPort",
            "ExternalPort",
            "PairStatus",
            "currentgame",
            "state",
            "LocalIP",
            "mac",
            "ServerCodecModeSupport",
        ] {
            assert!(root.get_child(name).is_some(), "{name} is missing");
        }
        assert_eq!(
            root.get_child("PairStatus").unwrap().get_text().unwrap(),
            "0"
        );
        assert!(!without_the_field(&xml).contains("NativeApi"));
        assert_same_as_before(&f, &xml, SERVERINFO_UNPAIRED);
    }
}

/// `xml` without `NativeApiVersion` is the pre-native-API answer `golden` (with the 3.0 offers
/// a default host makes), element by element. The host name, address, MAC and the live session and link readings come from the
/// machine, so only their presence is compared. The exact bytes are pinned in `native_tests.rs`.
fn assert_same_as_before(f: &Fixture, xml: &str, golden_template: &str) {
    let elements = |xml: &str| -> Vec<(String, String)> {
        let root = xmltree::Element::parse(xml.as_bytes()).unwrap();
        root.children
            .iter()
            .filter_map(|node| node.as_element())
            .map(|element| {
                let text = element.get_text().unwrap_or_default().into_owned();
                let volatile = [
                    "hostname",
                    "LocalIP",
                    "mac",
                    "RustHostSessionCount",
                    "RustHostPendingSessionCount",
                    "RustHostApplicationActive",
                    "RustHostProfile",
                    "PyroWaveHostLinkMbps",
                    // These follow the PC's display driver and frame limiter,
                    // so a CI runner without them answers differently.
                    "FrameLimiterEnabled",
                    "VirtualDisplayCapable",
                    "VirtualDisplayHDRCapable",
                ]
                .contains(&element.name.as_str());
                (
                    element.name.clone(),
                    if volatile { String::new() } else { text },
                )
            })
            .collect()
    };
    assert_eq!(
        elements(&without_the_field(xml)),
        elements(&golden(golden_template, f))
    );
}

#[tokio::test]
async fn serverinfo_for_a_paired_device_over_https_is_version_1() {
    let f = Fixture::new();
    f.client(0x071f1f00);
    let https = serverinfo_request(&f, true).await.text();
    assert_eq!(native_api_version(&https), "1");
    assert_same_as_before(&f, &https, SERVERINFO_PAIRED);
    // The same device on plain HTTP cannot be identified: version 0.
    let http = serverinfo_request(&f, false).await.text();
    assert_eq!(native_api_version(&http), "0");
}

#[tokio::test]
async fn serverinfo_drops_back_to_version_0_when_the_device_is_disabled_has_no_permissions_or_is_removed()
 {
    let f = Fixture::new();
    let client = f.client(ALL);
    let version = async || native_api_version(&serverinfo_request(&f, true).await.text());
    assert_eq!(version().await, "1");
    f.host.paired.write().unwrap().clients[0].enabled = false;
    assert_eq!(version().await, "0");
    f.host.paired.write().unwrap().clients[0].enabled = true;
    assert_eq!(version().await, "1");
    f.host.paired.write().unwrap().clients[0].perm = 0;
    assert_eq!(version().await, "0");
    f.host.paired.write().unwrap().clients[0].perm = client.perm;
    assert_eq!(version().await, "1");
    // Unpaired: the next request already sees it.
    f.host.paired.write().unwrap().clients.clear();
    assert_eq!(version().await, "0");
}

#[tokio::test]
async fn native_requests_do_not_change_what_moonlight_sees() {
    let s = Setup::new();
    *s.host().apps.write().unwrap() = [
        json!({"name": "Desktop", "uuid": "11111111-1111-4111-8111-111111111111"}),
        json!({"name": "Dota 2", "uuid": "22222222-2222-4222-8222-222222222222"}),
    ]
    .into_iter()
    .map(|app| serde_json::from_value(app).unwrap())
    .collect();
    let before = (
        serverinfo_request(&s.f, true).await.text(),
        send(&s.f, true, &s.connection, "GET", "/applist", None, vec![])
            .await
            .text(),
    );
    // A client that uses the native API reads everything and runs actions
    // that refuse (no session): none of it leaves a trace in Moonlight's view.
    s.host_control(true);
    for path in ["/capabilities", "/library", "/session", "/radeon"] {
        s.get(path).await;
    }
    for path in [
        "/session/disconnect",
        "/session/end",
        "/session/close-game",
        "/radeon/restore",
    ] {
        s.post(path).await;
    }
    let after = (
        serverinfo_request(&s.f, true).await.text(),
        send(&s.f, true, &s.connection, "GET", "/applist", None, vec![])
            .await
            .text(),
    );
    assert_eq!(before, after);
}

#[tokio::test]
async fn stock_cancel_on_ordinary_desktop_launch_stops_guests_and_waits_for_transition() {
    let s = Setup::new();
    s.host().set_reconnect_fixture(Arc::new(
        butterpollo_gamestream::reconnect_harness::Fixture::default(),
    ));
    let desktop = App::desktop();
    let app_id = desktop.id();
    *s.host().apps.write().unwrap() = vec![desktop];
    let launched = send(
        &s.f,
        true,
        &s.connection,
        "GET",
        &format!(
            "/launch?appid={app_id}&rikey=00112233445566778899aabbccddeeff&rikeyid=-1&corever=1&mode=640x480x60"
        ),
        None,
        vec![],
    )
    .await;
    assert!(
        launched.text().contains(r#"status_code="200""#),
        "{}",
        launched.text()
    );
    assert!(s.game_running());

    // Owner, a watching guest, the owner's second screen, and a pending guest launch.
    let owner_stream = s.f.session(s.client.clone(), Role::Stream);
    let second_screen = s.f.session(s.client.clone().second_screen(), Role::Stream);
    let _guest_conn = other_device(&s.f, VIEW_BIT | LIST, false);
    let guest_client = s
        .host()
        .paired
        .read()
        .unwrap()
        .clients
        .iter()
        .find(|c| c.uuid == "other-device")
        .unwrap()
        .clone();
    let guest_stream = s.f.session(guest_client.clone(), Role::Stream);
    let pending_guest = s.f.launch(guest_client, Role::Stream);
    s.host()
        .sessions
        .lock()
        .unwrap()
        .pending
        .insert(pending_guest.id.clone(), pending_guest);

    // While another operation holds `launch_transition`, `/cancel` waits instead
    // of answering 503 Busy, and performs no stop before the turn is free.
    let host = s.host().clone();
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        let _turn = host.launch_transition.lock().unwrap();
        locked_tx.send(()).unwrap();
        release_rx.recv().unwrap();
    });
    locked_rx.recv().unwrap();

    let gamestream = s.f.gamestream.clone();
    let connection = s.connection.clone();
    let cancel = tokio::spawn(async move {
        let response = nvhttp::router_with(gamestream, true, Some(native_api::router()))
            .layer(Extension(connection))
            .layer(Extension(butterpollo_stream::tls::ConnectionEnd::default()))
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/cancel")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let (parts, body) = response.into_parts();
        Reply {
            status: parts.status,
            headers: parts.headers,
            body: to_bytes(body, 1 << 20).await.unwrap().to_vec(),
        }
    });
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert!(
        !cancel.is_finished(),
        "/cancel must wait on launch_transition rather than answering early or 503 Busy"
    );
    assert!(!owner_stream.stopping());
    assert!(!guest_stream.stopping());
    assert!(!second_screen.stopping());
    assert!(s.game_running());

    release_tx.send(()).unwrap();
    holder.join().unwrap();

    let reply = cancel.await.unwrap();
    assert_eq!(
        (reply.status, reply.text().as_str()),
        (StatusCode::OK, CANCEL)
    );
    assert!(owner_stream.stopping());
    assert!(guest_stream.stopping());
    assert!(second_screen.stopping());
    assert!(s.host().sessions.lock().unwrap().pending.is_empty());
    assert!(!s.game_running());
    assert_eq!(s.state(), SessionState::Idle);
}

#[tokio::test]
async fn stock_cancel_with_launch_permission_alone_ends_the_streams_and_the_game() {
    // No Host control and no List or View: `/cancel` stays as stock Moonlight knows it and needs Launch only.
    let s = Setup::with(LAUNCH);
    let stream = s.streaming();
    let reply = send(&s.f, true, &s.connection, "GET", "/cancel", None, vec![]).await;
    assert_eq!(
        (reply.status, reply.text().as_str()),
        (StatusCode::OK, CANCEL)
    );
    assert!(stream.stopping());
    assert!(!s.game_running());
    assert_eq!(s.state(), SessionState::Idle);
    // Repeating it is the same plain answer.
    let again = send(&s.f, true, &s.connection, "GET", "/cancel", None, vec![]).await;
    assert_eq!(again.text(), CANCEL);
}

#[tokio::test]
async fn stock_cancel_closes_a_game_that_the_native_end_session_left_running() {
    let s = Setup::new();
    let _stream = s.streaming();
    assert_eq!(
        s.post("/session/end").await.session().state,
        SessionState::Idle
    );
    assert!(s.game_running());
    let reply = send(&s.f, true, &s.connection, "GET", "/cancel", None, vec![]).await;
    assert_eq!(reply.text(), CANCEL);
    assert!(!s.game_running());
}

#[tokio::test]
async fn stock_cancel_without_a_game_is_a_plain_answer_and_changes_nothing() {
    let s = Setup::new();
    let reply = send(&s.f, true, &s.connection, "GET", "/cancel", None, vec![]).await;
    assert_eq!(
        (reply.status, reply.text().as_str()),
        (StatusCode::OK, CANCEL)
    );
    assert_eq!(s.state(), SessionState::Idle);
    assert!(!s.game_running());
}

#[tokio::test]
async fn stock_cancel_without_launch_permission_is_refused_and_leaves_the_game() {
    let s = Setup::with(LIST | VIEW_BIT);
    s.run_game();
    let reply = send(&s.f, true, &s.connection, "GET", "/cancel", None, vec![]).await;
    // Moonlight's convention: HTTP 200 with the refusal in the XML status.
    assert_eq!(reply.status, StatusCode::OK);
    assert!(
        reply.text().contains(r#"status_code="401""#),
        "{}",
        reply.text()
    );
    assert!(!reply.text().contains("<cancel>1</cancel>"));
    assert!(s.game_running());
}

/// `/serverinfo` from `connection` with this `User-Agent`, if any.
async fn serverinfo_from(f: &Fixture, connection: &Connection, agent: Option<&str>) {
    let mut request = Request::builder().method("GET").uri("/serverinfo");
    if let Some(agent) = agent {
        request = request.header(header::USER_AGENT, agent);
    }
    let response = router(f.gamestream.clone(), true)
        .layer(Extension(connection.clone()))
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn serverinfo_keeps_a_paired_devices_user_agent_for_the_console() {
    let s = Setup::new();
    let agent = || {
        s.host()
            .client_agents
            .lock()
            .unwrap()
            .get(&s.client.uuid)
            .cloned()
    };
    serverinfo_from(&s.f, &s.connection, Some("Nightjar/3.2.0 (Android)")).await;
    assert_eq!(agent().as_deref(), Some("Nightjar/3.2.0 (Android)"));
    // A long header is cut, and a request without one forgets it.
    serverinfo_from(&s.f, &s.connection, Some(&"x".repeat(1000))).await;
    assert_eq!(agent().map(|a| a.len()), Some(256));
    serverinfo_from(&s.f, &s.connection, None).await;
    assert_eq!(agent(), None);
    // Over plain HTTP, or unpaired, the caller is nobody's device.
    serverinfo_from(&s.f, &s.f.connection(false), Some("Moonlight/6.1.0")).await;
    assert_eq!(agent(), None);
    let unpaired = Fixture::new();
    serverinfo_from(
        &unpaired,
        &unpaired.connection(true),
        Some("Moonlight/6.1.0"),
    )
    .await;
    assert!(unpaired.host.client_agents.lock().unwrap().is_empty());
}
