//! The native listener on ephemeral loopback sockets and an isolated host profile.
use super::*;
use axum::{
    body::Body,
    http::{Request as Http, header},
};
use butterpollo_crypto::spake2::{ClientPairing, cert_fingerprint_der, identity_fingerprint};
use butterpollo_stream::paired_https;
use butterpollo_stream::state::test_support::Fixture;
use butterpollo_web::native_api;
use rubylight_native::{
    Answer, Request, Stream, client_config,
    wire::{
        VERSION,
        hello::{ClientHello, HostHello, role},
        stream::{self, method},
    },
};
use rubylight_protocol::session_cipher::{PAKE_MAX_ATTEMPTS, PAKE_START_PATH};
use serde_json::{Value, json};
use tower::ServiceExt;

fn udp() -> UdpSocket {
    // Nightjar derives its base HTTP port as HTTPS port + 5 in test fixtures;
    // Windows ephemeral ports reach 65535 and would otherwise overflow u16.
    loop {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        if socket.local_addr().unwrap().port() <= u16::MAX - 5 {
            return socket;
        }
    }
}

fn setup(f: &Fixture) -> (Listener, Endpoint) {
    setup_with(f, native_api::router())
}

fn setup_with(f: &Fixture, routes: Router<Shared>) -> (Listener, Endpoint) {
    let host = listen(
        f.host.clone(),
        udp(),
        Arc::new(()),
        paired_https::router(f.host.clone(), routes),
    )
    .unwrap();
    let mut client = endpoint(udp(), None, Arc::new(())).unwrap();
    client.set_default_client_config(
        client_config(
            identity(&f.host).unwrap(),
            Some(&f.host.identity.der),
            false,
        )
        .unwrap(),
    );
    (host, client)
}

async fn connect(address: SocketAddr, client: &Endpoint) -> (Connection, Stream, HostHello) {
    let connection =
        Connection::new(client.connect(address, "localhost").unwrap().await.unwrap()).unwrap();
    let mut urgent = connection.open(stream::URGENT).await.unwrap();
    let mut data = vec![];
    let hello = ClientHello {
        version: VERSION,
        role: role::PLAY,
        ..Default::default()
    };
    assert!(hello.encode_into(&mut data));
    urgent.write_record(&data).await.unwrap();
    let reply = HostHello::decode(urgent.read_record(&mut data).await.unwrap()).unwrap();
    (connection, urgent, reply)
}

async fn call(c: &Connection, method: u16, json: Value) -> Answer {
    c.request(
        &Request {
            method,
            json: json.to_string().into_bytes(),
            ..Default::default()
        },
        0,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn native_shutdown_releases_displays_before_a_silent_client_drains() {
    use butterpollo_stream::{
        display_session::test_support::retained_display,
        session_end::{SessionEnd, Step},
    };

    let f = Fixture::new();
    f.client(u32::MAX);
    let display = retained_display(&f.host, &f.host.config_snapshot());
    f.host
        .app_display
        .lock()
        .unwrap()
        .insert("client".into(), (display, None));
    let (h, client) = setup(&f);
    let (c, _urgent, _) = connect(h.endpoint.local_addr().unwrap(), &client).await;
    // Send only the stream header. Hold a handler's stop receiver so that
    // even a fast loopback close cannot let the listener finish draining.
    let _unfinished = c.open(stream::REQUEST).await.unwrap();
    let handler = h.service.stopping.subscribe();
    let end = SessionEnd::default();
    assert!(!end.ended(Duration::ZERO));
    let drain = h.shutdown();
    assert!(*handler.borrow());
    assert!(!end.time_for(Step::Clients).is_zero());
    assert!(f.host.has_displays_to_release());
    f.host.release_displays_for_shutdown();
    assert!(!f.host.has_displays_to_release());
    assert!(!end.time_for(Step::Displays).is_zero());
    end.ready();

    let reason = timeout(Duration::from_secs(2), c.closed()).await.unwrap();
    assert!(
        matches!(reason, rubylight_native::quinn::ConnectionError::ApplicationClosed(e)
        if e.error_code == close::DONE.into())
    );
    drop(handler);
    drain.await;
}

#[tokio::test]
async fn unpaired_gets_only_identity_and_pairing_with_shared_lockouts() {
    let f = Fixture::new();
    let (h, client) = setup(&f);
    let (c, _urgent, hello) = connect(h.endpoint.local_addr().unwrap(), &client).await;
    assert_eq!(
        hello,
        HostHello {
            version: VERSION,
            ..Default::default()
        }
    );
    let info = call(&c, method::IDENTIFY, json!({})).await;
    assert_eq!(
        serde_json::from_slice::<Value>(&info.json).unwrap(),
        json!({"paired":false,"id":f.host.paired.read().unwrap().unique_id})
    );
    let session = parity::request("GET", "/api/native/v1/session", vec![], 0);
    assert!(c.request(&session, 1 << 20).await.is_err());
    for method in [
        method::LAUNCH,
        method::SUBSCRIBE,
        method::TEST,
        method::OPERATION,
    ] {
        assert!(
            c.request(
                &Request {
                    method,
                    ..Default::default()
                },
                0
            )
            .await
            .is_err()
        );
    }
    let own = cert_fingerprint_der(&f.host.identity.der);
    let host = identity_fingerprint(&f.host.identity);
    let (_, msg) = ClientPairing::begin("1234", &own, &host).unwrap();
    let wrong = json!({"unique_id":"test","client_msg_hex":hex::encode(msg),"otp_auth":"00","salt_hex":"0102030405060708090a0b0c0d0e0f10"});
    for _ in 0..PAKE_MAX_ATTEMPTS {
        assert_eq!(
            call(&c, method::PAIR_START, wrong.clone()).await.status,
            403
        );
    }
    let req = Http::post(PAKE_START_PATH)
        .extension(f.connection(true))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(wrong.to_string()))
        .unwrap();
    let reply = paired_https::router(f.host.clone(), Router::new())
        .oneshot(req)
        .await
        .unwrap();
    assert_eq!(reply.status(), 429);
}

#[tokio::test]
async fn enabled_device_loses_access_on_disable_or_removal_within_one_second() {
    for remove in [false, true] {
        let f = Fixture::new();
        f.client(u32::MAX);
        let (h, client) = setup(&f);
        let (c, _urgent, hello) = connect(h.endpoint.local_addr().unwrap(), &client).await;
        assert_eq!(hello.permissions, u32::MAX);
        assert_ne!(hello.run, [0; 16]);
        assert_eq!(call(&c, method::PLAN, json!({})).await.status, 501);
        {
            let mut paired = f.host.paired.write().unwrap();
            if remove {
                paired.clients.clear();
            } else {
                paired.clients[0].enabled = false;
            }
        }
        let request = Request {
            method: method::PLAN,
            ..Default::default()
        };
        timeout(Duration::from_secs(1), async {
            assert!(c.request(&request, 0).await.is_err());
            c.closed().await;
        })
        .await
        .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fifty_handshakes_beside_an_established_stream() {
    let f = Fixture::new();
    f.client(u32::MAX);
    let (h, client) = setup(&f);
    let address = h.endpoint.local_addr().unwrap();
    let (c, _urgent, hello) = connect(address, &client).await;
    let mut jobs = tokio::task::JoinSet::new();
    for _ in 0..50 {
        let client = client.clone();
        jobs.spawn(async move { connect(address, &client).await });
    }
    let mut replies = 0;
    while !jobs.is_empty() {
        let response = timeout(
            Duration::from_secs(2),
            call(&c, method::IDENTIFY, json!({})),
        )
        .await
        .unwrap();
        assert_eq!(response.status, 200);
        replies += 1;
        while let Some(joined) = jobs.try_join_next() {
            assert_eq!(joined.unwrap().2.run, hello.run);
        }
    }
    assert!(replies > 0);
}

#[tokio::test]
async fn one_time_pin_requires_both_confirmations_and_a_fresh_connection() {
    let f = Fixture::new();
    let (h, client) = setup(&f);
    let address = h.endpoint.local_addr().unwrap();
    let (c, _urgent, _) = connect(address, &client).await;
    let offer = f.host.paired.read().unwrap().offer(None);
    f.host.otp.lock().unwrap().typed = Some(butterpollo_stream::state::OneTimePin {
        pin: "1234".into(),
        passphrase: "test".into(),
        device_name: String::new(),
        created: std::time::Instant::now(),
        misses: Default::default(),
        permission: None,
        offer,
    });
    let salt = "0102030405060708090a0b0c0d0e0f10";
    let auth = butterpollo_crypto::crypto::hash(format!("1234{salt}test").as_bytes());
    let own = cert_fingerprint_der(&f.host.identity.der);
    let host = identity_fingerprint(&f.host.identity);
    let (pake, message) = ClientPairing::begin("1234", &own, &host).unwrap();
    let start=call(&c,method::PAIR_START,json!({"unique_id":"test","client_msg_hex":hex::encode(message),"otp_auth":hex::encode(auth),"salt_hex":salt})).await;
    assert_eq!(start.status, 200);
    let start: Value = serde_json::from_slice(&start.json).unwrap();
    let bytes = |field: &str| hex::decode(start[field].as_str().unwrap()).unwrap();
    let confirm = pake
        .finish(
            &bytes("host_msg_hex"),
            &bytes("host_confirm_hex").try_into().unwrap(),
        )
        .unwrap();
    let finish =
        json!({"session_id":start["session_id"],"client_confirm_hex":hex::encode(confirm)});
    assert_eq!(
        call(&c, method::PAIR_FINISH, finish.clone()).await.status,
        200
    );
    assert_eq!(call(&c, method::PAIR_FINISH, finish).await.status, 404);
    assert!(
        c.request(
            &Request {
                method: method::PLAN,
                ..Default::default()
            },
            0
        )
        .await
        .is_err()
    );
    c.close(close::DONE);
    let (_c, _urgent, hello) = connect(address, &client).await;
    assert_ne!(hello.permissions, 0);
}

mod concurrent;
mod parity;
mod push;

#[tokio::test]
async fn migrated_v2_device_must_present_its_own_key() {
    let f = Fixture::new();
    let (h, mut client) = setup(&f);
    let der = butterpollo_crypto::crypto::certificate_der(include_str!(
        "../../../core/crypto/testdata/moonlight-tv-client.pem"
    ))
    .unwrap();
    let private = include_str!("../../../core/crypto/testdata/moonlight-tv-client.key");
    let config = |key| {
        client_config(
            Identity {
                certificate: der.clone().into(),
                key,
            },
            Some(&f.host.identity.der),
            false,
        )
    };
    assert!(config(identity(&f.host).unwrap().key).is_err());
    let key = rustls_pemfile::private_key(&mut private.as_bytes())
        .unwrap()
        .unwrap();
    client.set_default_client_config(config(key).unwrap());
    let (c, _urgent, hello) = connect(h.endpoint.local_addr().unwrap(), &client).await;
    assert_eq!(hello.permissions, 0);
    assert_eq!(call(&c, method::IDENTIFY, json!({})).await.status, 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unanswered_initials_trigger_retry_and_leave_room_for_a_proven_address() {
    // Drop every reply at this test client's receive hook. None of its handshakes completes.
    #[derive(Debug)]
    struct Silent;
    impl Packets for Silent {
        fn punched(&self, _: SocketAddr) -> Option<(bool, bool)> {
            Some((false, false))
        }
    }
    let f = Fixture::new();
    f.client(u32::MAX);
    let (h, client) = setup(&f);
    let address = h.endpoint.local_addr().unwrap();
    let (live, _urgent, hello) = connect(address, &client).await;
    let mut silent = endpoint(udp(), None, Arc::new(Silent)).unwrap();
    silent.set_default_client_config(
        client_config(
            identity(&f.host).unwrap(),
            Some(&f.host.identity.der),
            false,
        )
        .unwrap(),
    );
    let pending: Vec<_> = (0..100)
        .map(|_| silent.connect(address, "localhost").unwrap())
        .collect();
    timeout(Duration::from_secs(5), async {
        while h.handshakes.available_permits() > HANDSHAKES - admission::UNPROVEN {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let (_next, _urgent, next) = connect(address, &client).await;
        assert_eq!(hello.run, next.run);
        assert_eq!(call(&live, method::IDENTIFY, json!({})).await.status, 200);
        assert_eq!(
            h.handshakes.available_permits(),
            HANDSHAKES - admission::UNPROVEN
        );
    })
    .await
    .unwrap();
    drop(pending);
}

#[tokio::test]
async fn wan_missing_and_wrong_invites_share_the_https_attempt_budget() {
    use axum::body::to_bytes;
    let f = Fixture::new();
    let mut peer = f.connection(true);
    peer.peer = "192.0.2.1:42".parse().unwrap();
    let own = cert_fingerprint_der(&f.host.identity.der);
    let host = identity_fingerprint(&f.host.identity);
    let (_, msg) = ClientPairing::begin("1234", &own, &host).unwrap();
    let router = paired_https::router(f.host.clone(), Router::new());
    let mut refusal = None;
    for attempt in 0..=PAKE_MAX_ATTEMPTS {
        let mut body = json!({"unique_id":"test","client_msg_hex":hex::encode(&msg)});
        let mut request = Http::post(PAKE_START_PATH).extension(peer.clone());
        if attempt % 2 == 0 {
            body["otp_auth"] = json!("00".repeat(32));
            body["salt_hex"] = json!("aa".repeat(16));
        }
        if attempt < PAKE_MAX_ATTEMPTS {
            request = request.extension(paired_https::NativePairing);
        }
        let reply = router
            .clone()
            .oneshot(
                request
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        if attempt == PAKE_MAX_ATTEMPTS {
            assert_eq!(reply.status(), 429);
        } else {
            assert_eq!(reply.status(), 403);
            let bytes = to_bytes(reply.into_body(), 4096).await.unwrap();
            assert_eq!(&bytes, refusal.get_or_insert(bytes.clone()));
        }
    }
}

#[tokio::test]
async fn refusal_after_the_unknown_device_deadline_is_delivered() {
    let f = Fixture::new();
    let routes = Router::new().route(
        PAKE_START_PATH,
        axum::routing::post(|| async {
            tokio::time::sleep(Duration::from_millis(15_100)).await;
            (
                axum::http::StatusCode::FORBIDDEN,
                axum::Json(json!({"paired": false})),
            )
        }),
    );
    let host = listen(f.host.clone(), udp(), Arc::new(()), routes).unwrap();
    let mut client = endpoint(udp(), None, Arc::new(())).unwrap();
    client.set_default_client_config(
        client_config(
            identity(&f.host).unwrap(),
            Some(&f.host.identity.der),
            false,
        )
        .unwrap(),
    );
    let (c, _urgent, _) = connect(host.endpoint.local_addr().unwrap(), &client).await;
    assert_eq!(call(&c, method::PAIR_APPROVAL, json!({})).await.status, 403);
}

pub(crate) fn second_device(f: &Fixture) -> Endpoint {
    let cert = include_str!("../../../core/crypto/testdata/moonlight-tv-client.pem");
    let private = include_str!("../../../core/crypto/testdata/moonlight-tv-client.key");
    let mut second = f.host.paired.read().unwrap().clients[0].clone();
    second.uuid = "other-device".into();
    second.cert = cert.into();
    f.host.paired.write().unwrap().clients.push(second);
    let identity = Identity {
        certificate: butterpollo_crypto::crypto::certificate_der(cert)
            .unwrap()
            .into(),
        key: rustls_pemfile::private_key(&mut private.as_bytes())
            .unwrap()
            .unwrap(),
    };
    let mut endpoint = endpoint(udp(), None, Arc::new(())).unwrap();
    endpoint.set_default_client_config(
        client_config(identity, Some(&f.host.identity.der), false).unwrap(),
    );
    endpoint
}

pub(crate) mod bulk;
