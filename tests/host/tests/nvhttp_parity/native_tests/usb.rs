//! `GET /usb/tunnel`: the setting, the device's permission and the token decide who opens it.
use super::*;
use butterpollo_session::usbip_doctor::Driver;
use butterpollo_stream::usb_forward::Vhci;
use rubylight_protocol::usb::{UsbMessage, UsbReason, UsbState};
use std::time::{Duration, Instant};

const TOKEN_HEADER: &str = "X-Rubylight-Usb-Token";
const UPGRADE: &str = "rubylight-usbip/1";
const SESSION: &str = "usb-session";

/// An installed driver; these requests never get as far as attaching.
struct Installed;
impl Vhci for Installed {
    fn installable(&self) -> bool {
        false
    }
    fn install(&self, _: &butterpollo_stream::state::Shared) -> anyhow::Result<()> {
        anyhow::bail!("the router tests install nothing")
    }
    /// Says so later than the host waits for it, as a busy PC does: the device waits a moment.
    fn locked(&self) -> bool {
        std::thread::sleep(Duration::from_millis(100));
        false
    }
    fn driver(&self) -> Driver {
        Driver::Works
    }
    fn is_driver(
        &self,
        _peer: std::net::SocketAddr,
        _relay: std::net::SocketAddr,
    ) -> anyhow::Result<bool> {
        anyhow::bail!("the router tests relay nothing")
    }
    fn attach(&self, _tcp_port: u16, _busid: &str) -> anyhow::Result<u32> {
        anyhow::bail!("the router tests attach nothing")
    }
    fn detach(&self, _port: u32, _tcp_port: u16, _busid: &str) -> anyhow::Result<()> {
        Ok(())
    }
    fn stop(&self, _tcp_port: u16, _busid: &str) -> anyhow::Result<()> {
        Ok(())
    }
}

fn set(s: &Setup, key: &str, value: &str) {
    s.host()
        .config
        .write()
        .unwrap()
        .values
        .insert(key.into(), value.into());
}

/// The console grants or revokes `allow_usb` for paired device `index`.
fn allow_usb(s: &Setup, index: usize, allowed: bool) -> Client {
    let mut paired = s.host().paired.write().unwrap();
    let client = &mut paired.clients[index];
    client.extra.insert("allow_usb".into(), allowed.into());
    client.clone()
}

/// The token the host hands `client` for a flash drive, as the client sends it.
fn token(s: &Setup, client: &Client) -> String {
    s.host().usb.on_message(
        SESSION,
        client,
        2,
        butterpollo_stream::usb_forward::test_support::rules(4),
        UsbMessage::AttachRequest {
            request_id: 1,
            vid: 0x0781,
            pid: 0x5581,
            class: 8,
            speed: 3,
            busid: "1-1".into(),
            name: "Flash drive".into(),
        },
    );
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        match &s.host().usb.take(SESSION, Instant::now())[..] {
            [UsbMessage::TunnelReady { token, .. }] => {
                return token.iter().map(|byte| format!("{byte:02x}")).collect();
            }
            messages if still_asking(messages) && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(10));
            }
            other => panic!("expected a TunnelReady, got {other:?}"),
        }
    }
}

/// The host does not know yet that the PC is not locked.
fn still_asking(messages: &[UsbMessage]) -> bool {
    matches!(
        messages,
        [] | [UsbMessage::Status {
            state: UsbState::Waiting,
            ..
        }]
    )
}

async fn open(s: &Setup, connection: &Connection, upgrade: &str, token: Option<&str>) -> Reply {
    let mut request = Request::builder()
        .method("GET")
        .uri(format!("{PREFIX}/usb/tunnel"))
        .header(header::CONNECTION, "upgrade")
        .header(header::UPGRADE, upgrade);
    if let Some(token) = token {
        request = request.header(TOKEN_HEADER, token);
    }
    let response = router(s.host().clone(), true)
        .layer(Extension(connection.clone()))
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let (parts, body) = response.into_parts();
    Reply {
        status: parts.status,
        headers: parts.headers,
        body: to_bytes(body, 1 << 20).await.unwrap().to_vec(),
    }
}

#[tokio::test]
async fn the_usb_tunnel_needs_the_setting_and_follows_the_devices_answer() {
    let s = Setup::with(u32::MAX);
    s.host().usb.set_vhci(Arc::new(Installed));
    let zero = "0".repeat(32);
    let reply = open(&s, &s.connection, UPGRADE, Some(&zero)).await;
    reply.assert_error(403, "usb_disabled");
    assert_eq!(reply.json()["error"]["setting"], "usb_forwarding");

    set(&s, "usb_forwarding", "enabled");
    // The owner's own device with Keyboard and Mouse needs no answer of its own.
    open(&s, &s.connection, UPGRADE, Some(&zero))
        .await
        .assert_error(404, "not_found");
    allow_usb(&s, 0, false);
    let reply = open(&s, &s.connection, UPGRADE, Some(&zero)).await;
    reply.assert_error(403, "usb_disabled");
    // The device's switch as the console labels it; "USB forwarding" is the host's setting.
    assert!(reply.text().contains("Turn on USB devices for this device"));
    allow_usb(&s, 0, true);
    open(&s, &s.connection, UPGRADE, Some(&zero))
        .await
        .assert_error(404, "not_found");
}

#[tokio::test]
async fn a_usb_tunnel_token_opens_once_for_the_device_that_asked() {
    let s = Setup::new();
    s.host().usb.set_vhci(Arc::new(Installed));
    set(&s, "usb_forwarding", "enabled");
    let client = allow_usb(&s, 0, true);
    let token = token(&s, &client);

    // `from_str_radix` alone would take a sign.
    let signed = "+f".repeat(16);
    for (upgrade, token) in [
        ("websocket", Some(token.as_str())),
        (UPGRADE, None),
        (UPGRADE, Some("not-a-token")),
        (UPGRADE, Some(signed.as_str())),
    ] {
        open(&s, &s.connection, upgrade, token)
            .await
            .assert_error(400, "invalid_request");
    }
    // Another paired device with USB forwarding can't use this device's token.
    let other = other_device(&s.f, ALL, false);
    allow_usb(&s, 1, true);
    open(&s, &other, UPGRADE, Some(&token))
        .await
        .assert_error(404, "not_found");

    let reply = open(
        &s,
        &s.connection,
        UPGRADE,
        Some(&token.to_ascii_uppercase()),
    )
    .await;
    assert_eq!(
        reply.status,
        StatusCode::SWITCHING_PROTOCOLS,
        "{}",
        reply.text()
    );
    assert_eq!(reply.headers[header::UPGRADE], UPGRADE);
    // A request outside a real connection has nothing to upgrade: the client hears it failed.
    let mut heard = Vec::new();
    for _ in 0..200 {
        heard = s.host().usb.take(SESSION, Instant::now());
        if !heard.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        matches!(
            heard[..],
            [UsbMessage::Status {
                request_id: 1,
                state: UsbState::Failed,
                reason: UsbReason::DeviceError
            }]
        ),
        "{heard:?}"
    );
    assert!(s.host().usb.list().is_empty());
    open(&s, &s.connection, UPGRADE, Some(&token))
        .await
        .assert_error(404, "not_found");
}

#[tokio::test]
async fn a_used_usb_tunnel_token_is_not_found_rather_than_over_the_limit() {
    let s = Setup::new();
    s.host().usb.set_vhci(Arc::new(Installed));
    set(&s, "usb_forwarding", "enabled");
    let client = allow_usb(&s, 0, true);
    let token = token(&s, &client);
    let bytes: [u8; 16] =
        std::array::from_fn(|at| u8::from_str_radix(&token[at * 2..at * 2 + 2], 16).unwrap());
    // Another tunnel already carries it.
    let _opened = s
        .host()
        .usb
        .claim(&bytes, &client.cert, Instant::now())
        .unwrap();
    let reply = open(&s, &s.connection, UPGRADE, Some(&token)).await;
    reply.assert_error(404, "not_found");
    assert!(reply.text().contains("already used"), "{}", reply.text());
}

async fn attach(s: &Setup, connection: &Connection, body: serde_json::Value) -> Reply {
    send(
        &s.f,
        true,
        connection,
        "POST",
        &format!("{PREFIX}/usb/attach"),
        Some("application/json"),
        body.to_string(),
    )
    .await
}

fn flash_drive(request_id: u32) -> Vec<u8> {
    let request = UsbMessage::AttachRequest {
        request_id,
        vid: 0x0781,
        pid: 0x5581,
        class: 8,
        speed: 3,
        busid: "1-1".into(),
        name: "Flash drive".into(),
    };
    request.encode().unwrap()
}

#[tokio::test]
async fn a_device_attaches_before_the_launch_under_the_control_streams_rules() {
    let s = Setup::new();
    s.host().usb.set_vhci(Arc::new(Installed));
    let answer = async |connection: &Connection, start: &str, message: Option<Vec<u8>>| {
        let body = serde_json::json!({"start": start, "message": message});
        let reply = attach(&s, connection, body).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
        let answer: rubylight_native_api::usb::UsbAttachAnswer =
            serde_json::from_slice(&reply.body).unwrap();
        let messages = answer.messages.iter();
        messages
            .map(|bytes| UsbMessage::decode(bytes).unwrap())
            .collect::<Vec<_>>()
    };
    let refused = |messages: &[UsbMessage]| match messages {
        [
            UsbMessage::Status {
                state: UsbState::Refused,
                reason,
                ..
            },
        ] => *reason,
        other => panic!("expected a refusal, got {other:?}"),
    };
    let ask = Some(flash_drive(1));
    let off = answer(&s.connection, "a1", ask.clone()).await;
    assert_eq!(refused(&off), UsbReason::Disabled);
    set(&s, "usb_forwarding", "enabled");
    allow_usb(&s, 0, false);
    let not_allowed = answer(&s.connection, "a1", ask.clone()).await;
    assert_eq!(refused(&not_allowed), UsbReason::Permission);

    allow_usb(&s, 0, true);
    let mut ready = answer(&s.connection, "a1", ask.clone()).await;
    let until = Instant::now() + Duration::from_secs(10);
    while still_asking(&ready) && Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(10)).await;
        ready = answer(&s.connection, "a1", None).await;
    }
    assert!(
        matches!(ready[..], [UsbMessage::TunnelReady { request_id: 1, .. }]),
        "{ready:?}"
    );
    assert!(answer(&s.connection, "a1", None).await.is_empty());
    assert_eq!(s.host().usb.list()[0].state, "waiting");
    // Another device's start of that name is its own.
    let other = other_device(&s.f, ALL, false);
    allow_usb(&s, 1, true);
    assert!(answer(&other, "a1", None).await.is_empty());
    assert_eq!(s.host().usb.list().len(), 1);

    for (start, message) in [
        ("", None),
        ("a/1", None),
        (&*"a".repeat(33), None),
        ("a1", Some(vec![2, 0, 0])),
    ] {
        let body = serde_json::json!({"start": start, "message": message});
        attach(&s, &s.connection, body)
            .await
            .assert_error(400, "invalid_request");
    }
}

#[tokio::test]
async fn a_device_that_joins_another_players_game_brings_nothing_before_that_players_yes() {
    let s = Setup::new();
    s.host().usb.set_vhci(Arc::new(Installed));
    set(&s, "usb_forwarding", "enabled");
    allow_usb(&s, 0, true);
    let other = other_device(&s.f, ALL, false);
    allow_usb(&s, 1, true);
    s.run_game();
    let ask = serde_json::json!({"start": "b1", "message": flash_drive(1)});

    set(&s, "guest_join", "ask");
    attach(&s, &other, ask.clone())
        .await
        .assert_error(409, "host_in_use");
    assert!(s.host().usb.list().is_empty());
    // It may still ask for news, and the player whose game runs brings their devices.
    let news = attach(&s, &other, serde_json::json!({"start": "b1"})).await;
    assert_eq!(news.status, StatusCode::OK, "{}", news.text());
    let own = attach(&s, &s.connection, ask.clone()).await;
    assert_eq!(own.status, StatusCode::OK, "{}", own.text());
    assert_eq!(s.host().usb.list().len(), 1);

    // Nobody has to be asked on this PC.
    set(&s, "guest_join", "off");
    let free = attach(&s, &other, ask).await;
    assert_eq!(free.status, StatusCode::OK, "{}", free.text());
    assert_eq!(s.host().usb.list().len(), 2);
}
