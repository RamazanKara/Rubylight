//! The paired HTTPS routes that are not Moonlight's, asked through the router: SPAKE2 pairing,
//! Play over the internet, quitting a named game, and what the router does for routes merged in.
use super::*;
use crate::{
    pairing_approvals::{Approval, Outcome, approvals},
    state::test_support::Fixture,
};
use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request},
};
use butterpollo_crypto::spake2::{ClientPairing, cert_fingerprint_der, identity_fingerprint};
use rubylight_protocol::session_cipher::{PAKE_FINISH_PATH, PAKE_MAX_ATTEMPTS, PAKE_START_PATH};
use serde_json::Value;
use tower::ServiceExt;

const SALT: &str = "0102030405060708090a0b0c0d0e0f10";

fn device() -> crypto::Identity {
    crypto::Identity::from_pem(
        include_str!("../../../../core/crypto/testdata/test-client.pem").into(),
        include_str!("../../../../core/crypto/testdata/test-client.key").into(),
    )
    .unwrap()
}

/// A new device on the home network, by the key it proved over TLS.
fn arriving(device: &crypto::Identity) -> Connection {
    Connection {
        peer: "192.168.1.50:54321".parse().unwrap(),
        local: "192.168.1.2:47984".parse().unwrap(),
        certificate: Some(device.der.clone()),
        tls: true,
        second_screen: false,
    }
}

async fn ask(
    router: Router,
    connection: &Connection,
    request: Request<Body>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let answer = router
        .layer(Extension(connection.clone()))
        .oneshot(request)
        .await
        .unwrap();
    let (parts, body) = answer.into_parts();
    let body = to_bytes(body, 1 << 20).await.unwrap();
    (parts.status, parts.headers, body.to_vec())
}

fn get_request(uri: &str) -> Request<Body> {
    Request::get(uri).body(Body::empty()).unwrap()
}

async fn post(
    f: &Fixture,
    connection: &Connection,
    path: &str,
    body: &Value,
) -> (StatusCode, Value) {
    let request = Request::post(path)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let (status, _, body) = ask(router(f.host.clone(), true), connection, request).await;
    (status, serde_json::from_slice(&body).unwrap())
}

/// Starts a pairing as Nightjar does, and answers the PC's challenge with `pin`. `link` has the
/// PIN and passphrase of a one-time PIN or an invite; without it somebody at the PC is asked.
async fn start(
    f: &Fixture,
    connection: &Connection,
    device: &crypto::Identity,
    pin: &str,
    link: Option<&str>,
) -> Value {
    let own = cert_fingerprint_der(&device.der);
    let host = identity_fingerprint(&f.host.identity);
    let (pake, message) = ClientPairing::begin(pin, &own, &host).unwrap();
    let mut body = json!({
        "unique_id": "phone", "name": "Phone", "client_msg_hex": hex::encode(message),
    });
    if let Some(passphrase) = link {
        let auth = crypto::hash(format!("{pin}{SALT}{passphrase}").as_bytes());
        body["otp_auth"] = hex::encode(auth).into();
        body["salt_hex"] = SALT.into();
    }
    let (status, started) = post(f, connection, PAKE_START_PATH, &body).await;
    assert_eq!(status, StatusCode::OK, "{started}");
    assert_eq!(started["host_cert_pem"], f.host.identity.certificate);
    let bytes = |key: &str| hex::decode(started[key].as_str().unwrap()).unwrap();
    let confirm = pake
        .finish(
            &bytes("host_msg_hex"),
            &bytes("host_confirm_hex").try_into().unwrap(),
        )
        .unwrap();
    json!({ "session_id": started["session_id"], "client_confirm_hex": hex::encode(confirm) })
}

fn paired_names(f: &Fixture) -> Vec<String> {
    let state = f.host.paired.read().unwrap();
    state.clients.iter().map(|c| c.name.clone()).collect()
}

#[tokio::test]
async fn pake_pairs_a_device_through_the_router_with_a_one_time_pin() {
    let f = Fixture::new();
    let device = device();
    let connection = arriving(&device);
    let offer = f.host.paired.read().unwrap().offer(None);
    f.host.otp.lock().unwrap().typed = Some(crate::state::OneTimePin {
        pin: "1234".into(),
        passphrase: "pass".into(),
        device_name: String::new(),
        created: Instant::now(),
        misses: Default::default(),
        permission: None,
        offer,
    });
    let finish = start(&f, &connection, &device, "1234", Some("pass")).await;
    let answer = post(&f, &connection, PAKE_FINISH_PATH, &finish).await;
    assert_eq!(answer, (StatusCode::OK, json!({"paired": true})));
    assert_eq!(paired_names(&f), ["Phone"]);
    // The session is used up.
    let (status, again) = post(&f, &connection, PAKE_FINISH_PATH, &finish).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        again,
        json!({"paired": false, "error": "unknown or expired SPAKE2 session"})
    );
}

#[tokio::test]
async fn the_pake_routes_take_only_a_short_post_over_tls_with_a_certificate() {
    let f = Fixture::new();
    let device = device();
    let proven = arriving(&device);
    for path in [PAKE_START_PATH, PAKE_FINISH_PATH] {
        let request = || {
            Request::post(path)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap()
        };
        let plain = router(f.host.clone(), false);
        assert_eq!(ask(plain, &proven, request()).await.0, 404, "{path}");
        let https = || router(f.host.clone(), true);
        assert_eq!(ask(https(), &proven, get_request(path)).await.0, 405);
        assert_eq!(ask(https(), &proven, request()).await.0, 422, "{path}");
        let long = Request::post(path)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(vec![b' '; (1 << 20) + 1]))
            .unwrap();
        assert_eq!(ask(https(), &proven, long).await.0, 413, "{path}");
    }
    // What a request carries is not looked at before who sends it.
    for (path, body) in [
        (
            PAKE_START_PATH,
            json!({"unique_id": "", "client_msg_hex": "x"}),
        ),
        (
            PAKE_FINISH_PATH,
            json!({"session_id": "", "client_confirm_hex": "x"}),
        ),
    ] {
        for (tls, certificate, error) in [
            (false, true, "TLS client authentication required"),
            (true, false, "client certificate required"),
        ] {
            let mut connection = proven.clone();
            connection.tls = tls;
            connection.certificate = connection.certificate.filter(|_| certificate);
            let answer = post(&f, &connection, path, &body).await;
            let refused = json!({"paired": false, "error": error});
            assert_eq!(answer, (StatusCode::FORBIDDEN, refused), "{path}");
        }
    }
    let (status, answer) = post(
        &f,
        &proven,
        PAKE_FINISH_PATH,
        &json!({"session_id": "", "client_confirm_hex": "00"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(answer["error"], "invalid client_confirm_hex");
}

/// Each refused start, in the order in which they are looked at: a request with every fault gets
/// the first answer, and loses one fault at a time.
#[tokio::test]
async fn a_pake_start_is_checked_in_the_same_order_as_ever() {
    let f = Fixture::new();
    let device = device();
    let connection = arriving(&device);
    let mut body = json!({
        "unique_id": "a b", "name": "", "client_msg_hex": "x",
        "otp_auth": "00", "salt_hex": SALT,
    });
    let set = |value: &str| {
        let mut config = f.host.config.write().unwrap();
        let key = "enable_pairing".to_owned();
        config.values.insert(key, value.into());
    };
    for _ in 0..PAKE_MAX_ATTEMPTS {
        // A wrong one-time PIN is an attempt.
        let own = cert_fingerprint_der(&device.der);
        let host = identity_fingerprint(&f.host.identity);
        let (_, message) = ClientPairing::begin("1234", &own, &host).unwrap();
        let wrong = json!({
            "unique_id": "phone", "client_msg_hex": hex::encode(message),
            "otp_auth": "00", "salt_hex": SALT,
        });
        let (status, _) = post(&f, &connection, PAKE_START_PATH, &wrong).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    set("false");
    let said = |status: u16, body: Value, error: &str| {
        assert_eq!(body, json!({"paired": false, "error": error}));
        status
    };
    let (status, answer) = post(&f, &connection, PAKE_START_PATH, &body).await;
    assert_eq!(
        said(status.as_u16(), answer, crate::pairing::PAIRING_OFF),
        403
    );
    set("true");
    let waits = "Too many pairings with this PC failed. Wait five minutes, then try again.";
    let (status, answer) = post(&f, &connection, PAKE_START_PATH, &body).await;
    assert_eq!(said(status.as_u16(), answer, waits), 429);
    // Another address has its own count.
    let mut elsewhere = connection.clone();
    elsewhere.peer = "192.168.1.51:54321".parse().unwrap();
    let (status, answer) = post(&f, &elsewhere, PAKE_START_PATH, &body).await;
    assert_eq!(said(status.as_u16(), answer, "invalid unique_id"), 400);
    body["unique_id"] = "phone".into();
    let (status, answer) = post(&f, &elsewhere, PAKE_START_PATH, &body).await;
    assert_eq!(said(status.as_u16(), answer, "invalid client_msg_hex"), 400);
    let name = butterpollo_crypto::pairing::validate_device_name("").unwrap_err();
    let name = name.to_string();
    for (bytes, error) in [
        (1, name.as_str()),
        (256, &name),
        (257, "invalid client_msg_hex"),
    ] {
        body["client_msg_hex"] = "00".repeat(bytes).into();
        let (status, answer) = post(&f, &elsewhere, PAKE_START_PATH, &body).await;
        assert_eq!(said(status.as_u16(), answer, error), 400, "{bytes}");
    }
}

#[tokio::test]
async fn pake_pairs_an_invited_guest_once() {
    let f = Fixture::new();
    let device = device();
    let connection = arriving(&device);
    let created = crate::invites::create(&f.host, None, None, None).unwrap();
    let link = rubylight_protocol::invite_uri::InviteUri::parse(&created.link).unwrap();
    let pin = rubylight_traverse::invite::pairing_pin(&link.secret);
    let finish = start(&f, &connection, &device, &pin, Some("invite")).await;
    let late = start(&f, &connection, &device, &pin, Some("invite")).await;
    // Asking again replaced the first challenge.
    let (status, _) = post(&f, &connection, PAKE_FINISH_PATH, &finish).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let answer = post(&f, &connection, PAKE_FINISH_PATH, &late).await;
    assert_eq!(answer, (StatusCode::OK, json!({"paired": true})));
    {
        let state = f.host.paired.read().unwrap();
        assert!(butterpollo_session::invites::invited_guest(&state.clients[0]).is_some());
    }
    assert_eq!(crate::invites::view(&f.host)["links"], json!([]), "spent");

    // Taken back between the two steps: nobody is paired.
    let f = Fixture::new();
    let created = crate::invites::create(&f.host, None, None, None).unwrap();
    let link = rubylight_protocol::invite_uri::InviteUri::parse(&created.link).unwrap();
    let pin = rubylight_traverse::invite::pairing_pin(&link.secret);
    let finish = start(&f, &connection, &device, &pin, Some("invite")).await;
    assert!(crate::invites::revoke(&f.host, created.id));
    let (status, answer) = post(&f, &connection, PAKE_FINISH_PATH, &finish).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(answer["error"], "invite pairing could not be completed");
    assert!(paired_names(&f).is_empty());
}

/// Types the PIN for the waiting device, as `approver` if another device did.
async fn approve(f: &Fixture, approver: Option<&str>) -> tokio::sync::oneshot::Receiver<Outcome> {
    let begun = Instant::now();
    while f.host.pins.lock().unwrap().is_empty() {
        assert!(begun.elapsed() < Duration::from_secs(20), "no PIN asked");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let (id, pending) = f.host.pins.lock().unwrap().pop_first().unwrap();
    let (outcome, told) = tokio::sync::oneshot::channel();
    approvals(&f.host).running.insert(
        id,
        Approval {
            approver_name: "Tablet".into(),
            device: "Phone".into(),
            address: pending.address,
            created: Instant::now(),
            outcome: Some(outcome),
        },
    );
    let entry = (
        "4321".into(),
        "Phone".into(),
        None,
        approver.map(str::to_owned),
    );
    assert!(pending.sender.send(entry).is_ok());
    told
}

#[tokio::test]
async fn pake_pairs_nobody_once_the_approver_may_not_approve_any_more() {
    let f = Fixture::new();
    // Paired, but without Approve new devices.
    let approver = f.client(u32::MAX);
    f.host.paired.write().unwrap().clients[0]
        .extra
        .remove(butterpollo_session::state::PAIRING_APPROVE_KEY);
    let device = device();
    let connection = arriving(&device);
    let (finish, told) = tokio::join!(
        start(&f, &connection, &device, "4321", None),
        approve(&f, Some(&approver.uuid)),
    );
    let (status, answer) = post(&f, &connection, PAKE_FINISH_PATH, &finish).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        answer["error"],
        "the device that approved this pairing no longer holds Approve new devices"
    );
    assert_eq!(paired_names(&f), [approver.name]);
    let revoked = Outcome::ApproverRevoked("Approve new devices");
    assert_eq!(told.await.unwrap(), revoked);
    assert_eq!(approvals(&f.host).wrong_pins_at("192.168.1.50"), 0);
}

#[tokio::test]
async fn pake_says_when_the_device_could_not_be_saved_and_counts_no_wrong_pin() {
    let f = Fixture::new();
    let device = device();
    let connection = arriving(&device);
    let (finish, told) = tokio::join!(
        start(&f, &connection, &device, "4321", None),
        approve(&f, None),
    );
    // A folder stands where the list of devices is written.
    let _ = std::fs::remove_file(&f.host.paired_path);
    std::fs::create_dir_all(f.host.paired_path.join("in the way")).unwrap();
    let (status, answer) = post(&f, &connection, PAKE_FINISH_PATH, &finish).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(answer["error"], "paired device could not be saved");
    assert!(paired_names(&f).is_empty());
    assert_eq!(told.await.unwrap(), Outcome::NotSaved);
    assert_eq!(approvals(&f.host).wrong_pins_at("192.168.1.50"), 0);
}

#[tokio::test]
async fn an_unknown_pake_session_is_a_404_until_the_address_has_to_wait() {
    let f = Fixture::new();
    let connection = arriving(&device());
    let unknown = json!({"session_id": "none", "client_confirm_hex": "00".repeat(32)});
    for _ in 0..=PAKE_MAX_ATTEMPTS {
        // Asking for a session that isn't there is no attempt.
        let (status, _) = post(&f, &connection, PAKE_FINISH_PATH, &unknown).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    let own = cert_fingerprint_der(connection.certificate.as_deref().unwrap());
    let host = identity_fingerprint(&f.host.identity);
    for _ in 0..PAKE_MAX_ATTEMPTS {
        let (_, message) = ClientPairing::begin("1234", &own, &host).unwrap();
        let wrong = json!({
            "unique_id": "phone", "client_msg_hex": hex::encode(message),
            "otp_auth": "00", "salt_hex": SALT,
        });
        let (status, answer) = post(&f, &connection, PAKE_START_PATH, &wrong).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(answer["error"], crate::state::ONE_TIME_PIN_SPENT);
    }
    let (status, answer) = post(&f, &connection, PAKE_FINISH_PATH, &unknown).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        answer["error"],
        "Too many pairings with this PC failed. Wait five minutes, then try again."
    );
}

#[tokio::test]
async fn internet_play_tells_only_a_paired_device_how_to_come_back() {
    let f = Fixture::new();
    let route = crate::internet_play::ROUTE;
    let get = |tls| {
        let request = get_request(route);
        let (host, connection) = (f.host.clone(), f.connection(tls));
        async move { ask(router(host, true), &connection, request).await }
    };
    let (status, _, body) = get(true).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body, json!({"error": CLIENT_NOT_PAIRED}));
    f.client(1 << 24);
    let (status, _, body) = get(false).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["error"], "TLS client authentication required");

    let (status, headers, body) = get(true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(headers[header::CONTENT_TYPE], "application/json");
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["version"], crate::internet_play::VERSION);
    assert_eq!(body["enabled"], false);
    assert!(body.get("secret").is_none());
    let plain = router(f.host.clone(), false);
    let plain = ask(plain, &f.connection(true), get_request(route)).await;
    assert_eq!(plain.0, StatusCode::NOT_FOUND);
}

/// `/api/native/v1` is merged in like this, and reads the second screen from the connection.
#[tokio::test]
async fn a_merged_route_knows_the_second_screen_and_keeps_the_1_mib_limit() {
    let f = Fixture::new();
    f.client(u32::MAX);
    async fn who(
        State(h): State<Shared>,
        Extension(connection): Extension<Connection>,
        _: Bytes,
    ) -> String {
        authenticated(&h, &connection, 0).unwrap().uuid
    }
    let request = |uri: &str, length: usize| {
        Request::builder()
            .method(Method::POST)
            .uri(uri)
            .body(Body::from(vec![0; length]))
            .unwrap()
    };
    let merged = || {
        let extra = Router::new().route("/merged", axum::routing::post(who));
        router_with(f.host.clone(), true, Some(extra))
    };
    let own = f.connection(true);
    let second = butterpollo_session::state::second_screen_uuid("parity-device");
    for (uri, uuid) in [
        ("/merged", "parity-device"),
        ("/merged?rlSecondScreen=0", "parity-device"),
        ("/merged?a=b&rlSecondScreen=1", second.as_str()),
    ] {
        let (status, _, body) = ask(merged(), &own, request(uri, 1 << 20)).await;
        assert_eq!((status, body), (StatusCode::OK, uuid.into()), "{uri}");
    }
    // What a connection said before does not stay.
    let mut marked = own.clone();
    marked.second_screen = true;
    let (_, _, body) = ask(merged(), &marked, request("/merged", 0)).await;
    assert_eq!(body, b"parity-device");
    let (status, ..) = ask(merged(), &own, request("/merged", (1 << 20) + 1)).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn cancel_game_ends_only_the_game_it_names() {
    use crate::workstation::games::{BackgroundGames, fake::Pad};
    use rubylight_native_api::session::GameTarget;
    let f = Fixture::new();
    let pad = Pad::plugged();
    let games: std::sync::Arc<dyn BackgroundGames> = std::sync::Arc::new(pad.clone());
    assert!(f.host.background_games.set(games).is_ok());
    let quit = |target: Option<String>, tls| {
        let query = target.map_or_else(String::new, |target| {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            query.append_pair("target", &target);
            format!("?{}", query.finish())
        });
        let request = get_request(&format!("/cancel-game{query}"));
        let (host, connection) = (f.host.clone(), f.connection(tls));
        async move {
            let (status, _, body) = ask(router(host, true), &connection, request).await;
            assert_eq!(status, StatusCode::OK, "the code is in the XML");
            String::from_utf8(body).unwrap()
        }
    };
    let answer = |code: u16, error: Option<&str>, fields: &str| {
        let error = error.map_or_else(String::new, |e| format!(" status_message=\"{e}\""));
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"{code}\"{error}>{fields}</root>"
        )
    };
    let mut client = f.client(u32::MAX);
    client.uuid = "device".into(); // Whose game the stand-in runs.
    f.host.paired.write().unwrap().clients[0].uuid = client.uuid.clone();
    let mut launch = f.launch(client, Role::Stream);
    launch.isolated = true;
    pad.bind_app(&launch.id, launch.app_id);
    let stream = f.stream(launch);
    let target = GameTarget::for_stream(stream.launch.app_id, &stream.launch.id);

    for malformed in [None, Some("nonsense".to_owned())] {
        let missing = answer(400, Some("A game to quit is required."), "");
        assert_eq!(quit(malformed, true).await, missing);
    }
    assert_eq!(
        quit(Some(target.to_string()), false).await,
        answer(401, Some("TLS client authentication required"), "")
    );
    let other = GameTarget::for_stream(target.app_id, &uuid::Uuid::new_v4().to_string());
    assert_eq!(
        quit(Some(other.to_string()), true).await,
        answer(409, Some("The running game changed."), "<cancel>0</cancel>")
    );
    assert!(!stream.stopping() && pad.status().is_some());
    let named = target.to_string();
    assert_eq!(
        quit(Some(named.clone()), true).await,
        answer(
            200,
            None,
            &format!(
                "<cancel>1</cancel><GameQuitTarget>{}</GameQuitTarget>",
                escape(&named)
            )
        )
    );
    assert!(stream.stopping() && pad.status().is_none());
}

/// Unpairing every device at once: no stream and nothing any of them held stays.
#[test]
fn unpairing_all_devices_ends_and_releases_each_of_them() {
    use crate::stream::clipboard_blobs::CLIPBOARD_BLOBS as store;
    let f = Fixture::new();
    let h = &f.host;
    let mut streams = Vec::new();
    let devices = ["first of all", "second of all", "second of all#screen2"];
    for uuid in devices {
        let mut client = f.client(u32::MAX);
        client.uuid = uuid.into();
        streams.push(f.session(client, Role::Stream));
        store.insert_blob(uuid, "image/png", vec![1], 10).unwrap();
    }
    // Streams end first; what is held goes with the second step.
    crate::device_access::end_all_devices(h);
    assert!(streams.iter().all(|stream| stream.stopping()));
    assert!(devices.iter().all(|uuid| store.blob_count(uuid) == 1));
    crate::device_access::release_all_devices(h);
    assert!(devices.iter().all(|uuid| store.blob_count(uuid) == 0));
}
