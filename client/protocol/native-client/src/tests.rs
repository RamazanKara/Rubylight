//! Exercise the real certificate proof, socket and stream framing on loopback alone.
use super::*;
use nightjar_engine::http::{
    HostClient,
    identity::tests::{fixture, fixture_host},
};
use rubylight_native::server_config;
use rustls::{RootCertStore, server::WebPkiClientVerifier};

#[test]
fn first_address_starts_without_registering_a_timer() {
    // No timer driver here. Even a timer due immediately needs one.
    let mut start = std::pin::pin!(wait_for_attempt(tokio::time::Instant::now()));
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(start.as_mut().poll(&mut cx).is_ready());
}

pub(crate) fn pair() -> (Endpoint, HostClient) {
    let (endpoint, pc, _) = pair_with(Arc::new(()));
    (endpoint, pc)
}

pub(crate) fn pair_with(
    hook: Arc<dyn rubylight_native::Packets>,
) -> (Endpoint, HostClient, UdpSocket) {
    let host = fixture_host();
    let client = fixture();
    let mut roots = RootCertStore::empty();
    roots.add(identity(&client).certificate).unwrap();
    let verifier = WebPkiClientVerifier::builder_with_provider(
        Arc::new(roots),
        Arc::new(rustls::crypto::ring::default_provider()),
    )
    .build()
    .unwrap();
    let (socket, port) = loop {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        if port <= u16::MAX - 5 {
            break (socket, port);
        }
    };
    let server = endpoint(
        socket.try_clone().unwrap(),
        Some(server_config(identity(&host), verifier).unwrap()),
        hook,
    )
    .unwrap();
    let pc = HostClient::new("127.0.0.1", port + 5, Arc::new(client))
        .unwrap()
        .with_https_port(port);
    pc.pin_server_certificate_der(Some(host.certificate_der().to_vec()));
    (server, pc, socket)
}

async fn hello(server: &Endpoint) -> (Connection, Stream) {
    hello_for(server, [1; 16]).await
}

async fn hello_for(server: &Endpoint, run: [u8; 16]) -> (Connection, Stream) {
    let conn = Connection::new(server.accept().await.unwrap().await.unwrap()).unwrap();
    let mut stream = conn.accept().await.unwrap();
    assert_eq!(stream.kind(), stream::URGENT);
    let mut buf = vec![];
    let hello = ClientHello::decode(stream.read_record(&mut buf).await.unwrap()).unwrap();
    assert_eq!(hello.version, wire::VERSION);
    buf.clear();
    assert!(
        HostHello {
            version: wire::VERSION,
            cipher: hello.fastest,
            run,
            ..Default::default()
        }
        .encode_into(&mut buf)
    );
    stream.write_record(&buf).await.unwrap();
    conn.paired();
    (conn, stream)
}

async fn accept(server: &Endpoint) -> (Connection, Stream) {
    let (conn, stream) = hello(server).await;
    subscribe(&conn, &[]).await;
    (conn, stream)
}

#[tokio::test]
async fn page_opens_once_and_closes_on_hide_or_lost_pin() {
    timeout(Duration::from_secs(8), async {
        let pages = Pages::new();
        let (server, pc) = pair();
        for hide in [true, false] {
            pages.show(&pc);
            let (conn, _urgent) = accept(&server).await;
            assert_eq!(pages.connected(), Some(true));
            pages.show(&pc.detached());
            assert!(
                timeout(Duration::from_millis(100), server.accept())
                    .await
                    .is_err()
            );
            if hide {
                pages.hide();
            } else {
                pc.pin_server_certificate_der(None);
                pages.show(&pc);
            }
            assert_eq!(pages.connected(), None);
            timeout(Duration::from_secs(1), conn.closed())
                .await
                .unwrap();
        }
    })
    .await
    .unwrap();
}

use nightjar_engine::http::{Error, page::TRANSPORT};
use rubylight_native::{
    Answer, Request,
    wire::{
        route::{RouteAnswer, RouteRequest},
        stream::{close, method},
    },
};

// Only tests exercising the engine's application-wide transport need to take this lock.
static GLOBAL: Pages = Pages::new();
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn installed() -> tokio::sync::MutexGuard<'static, ()> {
    let guard = SERIAL.lock().await;
    let _ = TRANSPORT.set(&GLOBAL);
    GLOBAL.hide();
    guard
}

async fn request(conn: &Connection) -> (Stream, Request) {
    let mut stream = conn.accept().await.unwrap();
    let request = stream.read_request(|_, _| Ok(1 << 20)).await.unwrap();
    (stream, request)
}

async fn answer_route(stream: Stream, status: u16, body: &[u8]) {
    let meta = RouteAnswer {
        kind: Some("application/json".into()),
        bytes: body.len() as u64,
        headers: vec![("etag", "\"v1\"".into())],
    };
    stream
        .answer(
            method::ROUTE,
            &Answer {
                status,
                json: meta.encode().unwrap().into_bytes(),
                body: body.to_vec(),
            },
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn page_routes_typed_calls_and_never_resends_a_lost_post() {
    let _guard = installed().await;
    timeout(Duration::from_secs(10), async {
        let (server, pc) = pair();
        let pc = pc.with_second_screen();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        pc.set_https_port(listener.local_addr().unwrap().port());
        listener.set_nonblocking(true).unwrap();
        GLOBAL.show(&pc);
        let (conn, _urgent) = accept(&server).await;
        let worker = tokio::task::spawn_blocking(move || {
            assert!(pc.microphone_busy().unwrap());
            assert!(pc.sleep(&"a".repeat(64)).unwrap().accepted);
            assert_eq!(
                pc.update_game("game").unwrap_err().http_status(),
                Some(403)
            );
            pc.update_game("game").unwrap_err()
        });
        let (s, read) = request(&conn).await;
        let route = RouteRequest::decode(&read.json).unwrap();
        assert_eq!(route.verb, "GET");
        assert!(route.target.starts_with("/api/native/v1/session?uniqueid="));
        assert!(route.target.ends_with("&rlSecondScreen=1"));
        answer_route(s, 200, br#"{"microphone_busy":true}"#).await;
        let (s, sleep) = request(&conn).await;
        let route = RouteRequest::decode(&sleep.json).unwrap();
        assert_eq!(route.verb, "POST");
        assert_eq!(route.target, format!("/power-actions/v1/sleep?token={}", "a".repeat(64)));
        assert_eq!(route.kind, None);
        assert!(sleep.body.is_empty() && sleep.operation != 0);
        let reply = br#"<root status_code="202" status_message="accepted">
            <PowerActionVersion>1</PowerActionVersion>
            <SleepSupported>1</SleepSupported><SleepAllowed>1</SleepAllowed>
            <SleepAvailable>0</SleepAvailable><SleepActiveSessionPolicy>idle-only</SleepActiveSessionPolicy>
            <SleepToken/><SleepTokenLifetimeSeconds>30</SleepTokenLifetimeSeconds>
            <SleepAccepted>1</SleepAccepted></root>"#;
        answer_route(s, 202, reply).await;
        let (s, post) = request(&conn).await;
        let route = RouteRequest::decode(&post.json).unwrap();
        assert_eq!(route.verb, "POST");
        assert_eq!(route.kind.as_deref(), Some("application/json"));
        assert_eq!(post.body, br#"{"install_id":"game"}"#);
        assert_ne!(post.operation, 0);
        answer_route(s, 403, b"{}").await;
        let (_s, lost) = request(&conn).await;
        assert_ne!(post.operation, lost.operation);
        conn.close(close::AGAIN);
        let (next, _urgent) = hello(&server).await;
        let (s, check) = recovery(&next).await;
        assert_eq!(check.method, method::OPERATION);
        assert_eq!(check.operation, lost.operation);
        assert_eq!(check.json, br#"{"second_screen":true}"#);
        s.answer(method::OPERATION, &Answer {
            status: 404, json: b"{}".to_vec(), body: vec![],
        }).await.unwrap();
        assert!(matches!(worker.await.unwrap(), Error::Io(e) if e.kind() == io::ErrorKind::Other));
        assert!(timeout(Duration::from_millis(100), next.accept()).await.is_err());
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        GLOBAL.hide();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn page_without_a_hello_falls_back_to_pinned_https_before_dispatch() {
    use std::io::{Read, Write};
    let _guard = installed().await;
    timeout(Duration::from_secs(8), async {
        let (_silent, pc) = pair();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        pc.set_https_port(listener.local_addr().unwrap().port());
        GLOBAL.show(&pc);
        let call = tokio::task::spawn_blocking(move || pc.update_game("game"));
        // Even with an unresponsive UDP listener, the original HTTPS request
        // must start before the two-second QUIC connect budget runs out.
        let (socket, _) = timeout(CONNECT / 2, listener.accept())
            .await
            .expect("HTTPS waited for the QUIC handshake")
            .unwrap();
        let socket = socket.into_std().unwrap();
        tokio::task::spawn_blocking(move || {
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let host = identity(&fixture_host());
            let config = rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![host.certificate], host.key)
            .unwrap();
            let tls = rustls::ServerConnection::new(Arc::new(config)).unwrap();
            let mut https = rustls::StreamOwned::new(tls, socket);
            let mut request = Vec::new();
            while !request.ends_with(br#"{"install_id":"game"}"#) {
                let mut bytes = [0; 2048];
                let len = https.read(&mut bytes).unwrap();
                assert!(len > 0 && request.len() < 4096);
                request.extend_from_slice(&bytes[..len]);
            }
            assert!(request.starts_with(b"POST /api/native/v1/library/update?"));
            https
                .write_all(
                    b"HTTP/1.1 403 Forbidden\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                )
                .unwrap();
            https.flush().unwrap();
        })
        .await
        .unwrap();
        assert_eq!(call.await.unwrap().unwrap_err().http_status(), Some(403));
        GLOBAL.hide();
    })
    .await
    .unwrap();
}

use rubylight_native::{
    push::{Refused, Subscribed, Subscription},
    wire::record::{
        FETCH, State,
        resource::{AUDIO, DISPLAYS, GUESTS, HOST, SESSION},
    },
};

// OPERATION and SUBSCRIBE are independent.
// Require exactly one of each and allow either request stream to open first.
async fn recovery(conn: &Connection) -> (Stream, Request) {
    let first = request(conn).await;
    let second = request(conn).await;
    let (subscription, recovery) = if first.1.method == method::SUBSCRIBE {
        (first, second)
    } else {
        (second, first)
    };
    answer_subscription(subscription, &[]).await;
    recovery
}

async fn subscribe(conn: &Connection, accepted: &[u16]) {
    answer_subscription(request(conn).await, accepted).await;
}

async fn answer_subscription((s, ask): (Stream, Request), accepted: &[u16]) {
    assert_eq!(ask.method, method::SUBSCRIBE);
    let list: Subscription = serde_json::from_slice(&ask.json).unwrap();
    assert_eq!(list.resources, [SESSION, GUESTS, DISPLAYS, AUDIO, HOST]);
    let reply = Subscribed {
        accepted: accepted.to_vec(),
        refused: list
            .resources
            .into_iter()
            .filter(|id| !accepted.contains(id))
            .map(|resource| Refused {
                resource,
                reason: record::reason::NO_RIGHT,
            })
            .collect(),
    };
    s.answer(
        method::SUBSCRIBE,
        &Answer {
            status: 200,
            json: serde_json::to_vec(&reply).unwrap(),
            body: Vec::new(),
        },
    )
    .await
    .unwrap();
}

async fn push(state: &mut Stream, change: State<'_>) {
    let mut buf = vec![];
    assert!(change.encode_into(&mut buf));
    state.write_record(&buf).await.unwrap();
}

fn changed(resource: u16, revision: u64, json: &[u8]) -> State<'_> {
    State::Changed {
        resource,
        revision,
        flags: if json.is_empty() { FETCH } else { 0 },
        json,
    }
}

const SESSION_BODY: &[u8] =
    br#"{"revision":7,"state":"idle","owner":"none","game_running":false,"actions":[]}"#;
pub(super) const HOST_BODY: &[u8] = br#"<root status_code="200"><uniqueid>PC</uniqueid><PairStatus>1</PairStatus><state>SUNSHINE_SERVER_FREE</state></root>"#;

async fn until(mut condition: impl FnMut() -> bool) {
    timeout(Duration::from_secs(2), async {
        while !condition() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn page_push_replaces_only_the_corresponding_get_after_its_first_body() {
    use nightjar_engine::http::page::Transport;
    let _guard = installed().await;
    timeout(Duration::from_secs(10), async {
        let (server, pc) = pair();
        GLOBAL.show(&pc);
        let (conn, _urgent) = hello(&server).await;
        subscribe(&conn, &[SESSION, GUESTS, DISPLAYS, AUDIO, HOST]).await;
        let mut state = conn.open(stream::STATE).await.unwrap();
        // An accepted resource is still polled before its first Changed.
        let borrower = pc.detached();
        let reading = tokio::task::spawn_blocking(move || borrower.session().unwrap());
        let (s, poll) = request(&conn).await;
        assert!(
            RouteRequest::decode(&poll.json)
                .unwrap()
                .target
                .starts_with("/api/native/v1/session?")
        );
        answer_route(s, 200, SESSION_BODY).await;
        let session = reading.await.unwrap();
        for change in [
            changed(SESSION, 1, SESSION_BODY),
            changed(GUESTS, 5, br#"{"manage":true}"#),
            changed(GUESTS, 4, br#"{"manage":false}"#),
            changed(DISPLAYS, 0, br#"{"eligible":true}"#),
            changed(AUDIO, 1, br#"{"revision":1,"settings":[]}"#),
            changed(AUDIO, 2, br#"{"revision":2,"settings":[]}"#),
            changed(HOST, 1, b""),
        ] {
            push(&mut state, change).await;
        }
        let peer = pc.page_peer().unwrap();
        let (s, fetch) = request(&conn).await;
        let route = RouteRequest::decode(&fetch.json).unwrap();
        assert!(route.target.starts_with("/serverinfo?uniqueid="));
        assert!(GLOBAL.status(&peer).is_none());
        answer_route(s, 200, HOST_BODY).await;
        until(|| GLOBAL.status(&peer).is_some()).await;
        assert_eq!(
            GLOBAL.status(&peer).unwrap().connected_peer,
            Some(std::net::SocketAddr::new(
                server.local_addr().unwrap().ip().to_canonical(),
                peer.https
            ))
        );
        let borrower = pc.detached();
        let reads = tokio::task::spawn_blocking(move || {
            assert_eq!(borrower.session().unwrap(), session);
            assert!(borrower.session_guests().unwrap().manage);
            assert!(borrower.session_displays().unwrap().eligible);
            assert_eq!(borrower.audio().unwrap().revision, 2);
            assert_eq!(borrower.server_info_polled(true).unwrap().0.unique_id, "PC");
        });
        reads.await.unwrap();
        assert!(
            timeout(Duration::from_millis(100), conn.accept())
                .await
                .is_err()
        );
        // Retiring guests cannot affect the session. A stale push cannot reinstate it.
        push(
            &mut state,
            State::SubscriptionEnded {
                resource: GUESTS,
                reason: 1,
            },
        )
        .await;
        push(&mut state, changed(GUESTS, 6, br#"{"manage":true}"#)).await;
        push(&mut state, changed(HOST, 2, b"")).await;
        let (s, _) = request(&conn).await;
        // A pending refresh keeps the last complete status. A refusal withdraws it.
        assert!(GLOBAL.status(&peer).is_some());
        answer_route(s, 403, b"").await;
        until(|| GLOBAL.status(&peer).is_none()).await;
        push(&mut state, changed(HOST, 3, b"")).await;
        let (s, _) = request(&conn).await;
        answer_route(s, 200, HOST_BODY).await;
        let borrower = pc.detached();
        let reads = tokio::task::spawn_blocking(move || {
            assert_eq!(borrower.session().unwrap().revision, 7);
            assert!(!borrower.session_guests().unwrap().manage);
        });
        let (s, guests) = request(&conn).await;
        assert!(
            RouteRequest::decode(&guests.json)
                .unwrap()
                .target
                .starts_with("/api/native/v1/session/guests?")
        );
        answer_route(s, 200, b"{}").await;
        reads.await.unwrap();
        until(|| GLOBAL.status(&peer).is_some()).await;
        // An unrecognized form withdraws all cached replies.
        push(
            &mut state,
            State::Changed {
                resource: SESSION,
                revision: 2,
                flags: 0x80,
                json: b"",
            },
        )
        .await;
        until(|| GLOBAL.status(&peer).is_none()).await;
        let read = tokio::task::spawn_blocking(move || pc.session().unwrap());
        let (s, _) = request(&conn).await;
        answer_route(s, 200, SESSION_BODY).await;
        read.await.unwrap();
        GLOBAL.hide();
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn page_push_cannot_restore_an_ended_fetch_or_survive_loss_or_hide() {
    use nightjar_engine::http::page::Transport;
    let _guard = installed().await;
    timeout(Duration::from_secs(8), async {
        let (server, pc) = pair();
        let peer = pc.page_peer().unwrap();
        for hide in [true, false] {
            GLOBAL.show(&pc);
            let (conn, _urgent) = hello(&server).await;
            subscribe(&conn, &[SESSION, HOST]).await;
            let mut state = conn.open(stream::STATE).await.unwrap();
            push(&mut state, changed(SESSION, 1, b"")).await;
            let (pending, _) = request(&conn).await;
            push(
                &mut state,
                State::SubscriptionEnded {
                    resource: SESSION,
                    reason: record::reason::NO_RIGHT,
                },
            )
            .await;
            push(&mut state, changed(HOST, 1, b"")).await;
            let (host, _) = request(&conn).await;
            answer_route(host, 200, HOST_BODY).await;
            until(|| GLOBAL.status(&peer).is_some()).await;
            // The late FETCH may already have been reset on the wire.
            let meta = RouteAnswer {
                bytes: SESSION_BODY.len() as u64,
                ..Default::default()
            };
            let _ = pending
                .answer(
                    method::ROUTE,
                    &Answer {
                        status: 200,
                        json: meta.encode().unwrap().into_bytes(),
                        body: SESSION_BODY.to_vec(),
                    },
                )
                .await;
            let pc = pc.detached();
            let read = tokio::task::spawn_blocking(move || pc.session().unwrap());
            let (s, poll) = request(&conn).await;
            assert!(
                RouteRequest::decode(&poll.json)
                    .unwrap()
                    .target
                    .starts_with("/api/native/v1/session?")
            );
            answer_route(s, 200, SESSION_BODY).await;
            read.await.unwrap();
            if hide {
                GLOBAL.hide();
            } else {
                conn.close(close::REVOKED);
            }
            until(|| GLOBAL.status(&peer).is_none()).await;
            assert!(
                timeout(Duration::from_millis(100), server.accept())
                    .await
                    .is_err()
            );
        }
        GLOBAL.hide();
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn page_asks_once_for_the_saved_reply_and_forgets_ids_after_restart() {
    let _guard = installed().await;
    timeout(Duration::from_secs(12), async {
        for status in [Some(200), Some(403), Some(410), None] {
            let (server, pc) = pair();
            GLOBAL.show(&pc);
            let (conn, _urgent) = accept(&server).await;
            let worker = tokio::task::spawn_blocking(move || pc.update_game("game").unwrap_err());
            let (_s, lost) = request(&conn).await;
            conn.close(close::AGAIN);
            let run = if status.is_some() { [1; 16] } else { [2; 16] };
            let (next, _urgent) = hello_for(&server, run).await;
            if let Some(status) = status {
                let (s, check) = recovery(&next).await;
                assert_eq!(check.method, method::OPERATION);
                assert_eq!(check.operation, lost.operation);
                let json = if status == 200 {
                    r#"{"status":409,"bytes":2}"#
                } else {
                    "{}"
                };
                s.answer(
                    method::OPERATION,
                    &Answer {
                        status,
                        json: json.as_bytes().to_vec(),
                        body: if status == 200 {
                            b"{}".to_vec()
                        } else {
                            vec![]
                        },
                    },
                )
                .await
                .unwrap();
            } else {
                subscribe(&next, &[]).await;
            }
            let error = worker.await.unwrap();
            if status == Some(200) {
                assert_eq!(error.http_status(), Some(409));
            } else {
                assert!(nightjar_engine::http::page::may_have_changed(&error));
            }
            assert!(
                timeout(Duration::from_millis(80), next.accept())
                    .await
                    .is_err()
            );
            GLOBAL.hide();
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn a_reset_stream_recovers_put_with_etag_without_interrupting_a_sibling() {
    use nightjar_engine::http::{HubPutResult, native_api::power::PcPower, page::may_have_changed};
    let _guard = installed().await;
    timeout(Duration::from_secs(8), async {
        let (server, pc) = pair();
        GLOBAL.show(&pc);
        let (conn, _urgent) = accept(&server).await;
        let pc = Arc::new(pc);
        let second = pc.clone();
        let other = tokio::task::spawn_blocking(move || second.microphone_busy());
        let (sibling, read) = request(&conn).await;
        assert_eq!(read.operation, 0);
        let worker = tokio::task::spawn_blocking(move || {
            let saved = pc.put_hub_profile("couch", "5", &Default::default()).unwrap();
            assert!(matches!(saved, HubPutResult::Saved{profile,etag} if profile.revision == 6 && etag.as_deref() == Some("\"6\"")));
            for error in [
                pc.power_pc(PcPower::Restart, "test").unwrap_err(),
                pc.send_clipboard("pending").unwrap_err(),
                pc.couch_menu(true).unwrap_err(),
                pc.put_hub_profile("couch", "6", &Default::default()).unwrap_err(),
                pc.delete_hub_profile("couch", "6").unwrap_err(),
            ] {
                assert!(may_have_changed(&error), "{error}");
            }
        });
        let (mut stream, put) = request(&conn).await;
        assert_eq!(RouteRequest::decode(&put.json).unwrap().verb, "PUT");
        assert_ne!(put.operation, 0);
        stream.reset(close::TIME);
        let (check, ask) = request(&conn).await;
        assert_eq!((ask.method, ask.operation), (method::OPERATION, put.operation));
        assert_eq!(ask.json, b"{}");
        let body = br#"{"revision":6}"#;
        let meta = serde_json::json!({"status":200,"bytes":body.len(),"headers":{"etag":"\"6\""}});
        check.answer(method::OPERATION, &Answer {
            status: 200, json: meta.to_string().into_bytes(), body: body.to_vec(),
        }).await.unwrap();
        answer_route(sibling, 200, br#"{"microphone_busy":true}"#).await;
        assert!(other.await.unwrap().unwrap());
        for verb in ["POST", "POST", "POST", "PUT", "DELETE"] {
            let (mut stream, pending) = request(&conn).await;
            assert_eq!(RouteRequest::decode(&pending.json).unwrap().verb, verb);
            stream.reset(close::TIME);
            let (check, ask) = request(&conn).await;
            assert_eq!((ask.method, ask.operation), (method::OPERATION, pending.operation));
            check.answer(method::OPERATION, &Answer {status:202, json:b"{}".to_vec(), body:vec![]}).await.unwrap();
        }
        worker.await.unwrap();
        assert!(conn.close_reason().is_none());
        GLOBAL.hide();
    }).await.unwrap();
}

#[tokio::test]
async fn page_push_revisions_follow_the_run_and_bodies_never_cross_connections() {
    use nightjar_engine::http::page::Transport;
    let _guard = installed().await;
    timeout(Duration::from_secs(8), async {
        for same_run in [true, false] {
            let (server, pc) = pair();
            let peer = pc.page_peer().unwrap();
            GLOBAL.show(&pc);
            let (conn, _urgent) = hello(&server).await;
            subscribe(&conn, &[HOST]).await;
            let mut state = conn.open(stream::STATE).await.unwrap();
            push(&mut state, changed(HOST, 5, b"")).await;
            let (s, _) = request(&conn).await;
            answer_route(s, 200, HOST_BODY).await;
            until(|| GLOBAL.status(&peer).is_some()).await;
            conn.close(close::AGAIN);
            let run = if same_run { [1; 16] } else { [2; 16] };
            let (next, _urgent) = hello_for(&server, run).await;
            subscribe(&next, &[HOST]).await;
            assert!(GLOBAL.status(&peer).is_none());
            let mut state = next.open(stream::STATE).await.unwrap();
            push(&mut state, changed(HOST, 4, b"")).await;
            if same_run {
                assert!(
                    timeout(Duration::from_millis(100), next.accept())
                        .await
                        .is_err()
                );
                push(&mut state, changed(HOST, 5, b"")).await;
            }
            let (s, _) = request(&next).await;
            answer_route(s, 200, HOST_BODY).await;
            until(|| GLOBAL.status(&peer).is_some()).await;
            GLOBAL.hide();
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn page_keeps_conditional_reads_and_writes_on_the_same_native_connection() {
    use nightjar_engine::http::{HubDeleteResult, HubSnapshotResult};
    let _guard = installed().await;
    timeout(Duration::from_secs(8), async {
        let (server, pc) = pair();
        GLOBAL.show(&pc);
        let (conn, _urgent) = accept(&server).await;
        let worker = tokio::task::spawn_blocking(move || {
            assert_eq!(
                pc.hub_snapshot(Some("\"rev:5\""), false).unwrap(),
                HubSnapshotResult::NotModified
            );
            assert!(matches!(
                pc.delete_hub_profile("couch", "6").unwrap(),
                HubDeleteResult::Deleted(result) if result.deleted && result.snapshot_revision == 7
            ));
        });
        let (s, read) = request(&conn).await;
        let route = RouteRequest::decode(&read.json).unwrap();
        assert_eq!(route.verb, "GET");
        assert_eq!(read.operation, 0);
        assert_eq!(route.headers, [("if-none-match", "\"rev:5\"".into())]);
        answer_route(s, 304, b"").await;
        let (s, delete) = request(&conn).await;
        let route = RouteRequest::decode(&delete.json).unwrap();
        assert_eq!(route.verb, "DELETE");
        assert_ne!(delete.operation, 0);
        assert_eq!(route.headers, [("if-match", "\"6\"".into())]);
        answer_route(s, 200, br#"{"deleted":true,"snapshot_revision":7}"#).await;
        worker.await.unwrap();
        GLOBAL.hide();
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn second_screen_state_needs_the_right_role_and_a_live_publisher() {
    use nightjar_engine::http::page::Transport;
    let _guard = installed().await;
    timeout(Duration::from_secs(12), async {
        let (server, pc) = pair();
        let pc = pc.with_second_screen();
        let peer = pc.page_peer().unwrap();
        GLOBAL.show(&pc);
        let (conn, _urgent) = hello(&server).await;
        let sub = request(&conn).await;
        assert!(
            serde_json::from_slice::<Subscription>(&sub.1.json)
                .unwrap()
                .second_screen
        );
        answer_subscription(sub, &[HOST, SESSION]).await;
        let mut state = conn.open(stream::STATE).await.unwrap();
        push(&mut state, changed(SESSION, 1, SESSION_BODY)).await;
        push(&mut state, changed(HOST, 1, b"")).await;
        let (s, fetch) = request(&conn).await;
        assert!(
            RouteRequest::decode(&fetch.json)
                .unwrap()
                .target
                .ends_with("&rlSecondScreen=1")
        );
        answer_route(s, 200, HOST_BODY).await;
        until(|| GLOBAL.status(&peer).is_some()).await;
        assert_eq!(
            GLOBAL.status(&peer).unwrap().connected_peer,
            Some(std::net::SocketAddr::new(
                server.local_addr().unwrap().ip().to_canonical(),
                peer.https
            ))
        );
        {
            let page = GLOBAL.page.lock().unwrap();
            let page = page.as_ref().unwrap();
            let live = page.link.current().unwrap();
            let second = peer.get_target("api/native/v1/session");
            let primary = second.strip_suffix("&rlSecondScreen=1").unwrap();
            assert!(live.push.get(primary, 1 << 20).is_none());
            assert!(live.push.get(&second, 1 << 20).is_some());
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        push(&mut state, State::Heartbeat).await;
        tokio::time::sleep(Duration::from_millis(3300)).await;
        assert!(GLOBAL.status(&peer).is_some());
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(GLOBAL.status(&peer).is_none());
        assert_eq!(GLOBAL.connected(), Some(false));
        // No change can keep a stale state stream alive through a QUIC ACK.
        assert!(conn.close_reason().is_none());
        GLOBAL.hide();
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn non_dns_name_uses_the_peer_ip_and_a_silent_first_family_cannot_block_ipv4() {
    let (server, pc) = pair();
    let peer = pc.page_peer().unwrap();
    let config = client_config(identity(pc.identity().unwrap()), Some(&peer.pin), false).unwrap();
    let silent = UdpSocket::bind("[::1]:0").unwrap();
    let v6 = silent.local_addr().unwrap();
    let v4 = server.local_addr().unwrap();
    let addresses = transport::interleave_address_families(&[v6, v6, v4]);
    assert_eq!(addresses[1], v4);
    let name = transport::Host::parse("GAMING PC").unwrap();
    let (connected, _server) = timeout(CONNECT, async {
        tokio::join!(race(&name, addresses, config), hello(&server))
    })
    .await
    .unwrap();
    let (_endpoint, conn, _urgent, _, _) = connected.unwrap();
    assert_eq!(conn.remote_address(), v4);
}

#[tokio::test]
async fn unanswered_udp_is_remembered_per_host_until_network_reset_or_ten_minutes() {
    let pages = Pages::new();
    let (server, pc) = pair();
    let peer = pc.page_peer().unwrap();
    pages.show(&pc);
    let initial = timeout(CONNECT, server.accept()).await.unwrap().unwrap();
    tokio::time::sleep(CONNECT + Duration::from_millis(150)).await;
    pages.hide();
    assert!(pages.blocked(&peer));
    pages.show(&pc);
    assert!(
        timeout(Duration::from_millis(200), server.accept())
            .await
            .is_err()
    );
    pages.misses.lock().unwrap()[0].at -= RETRY_AFTER;
    assert!(!pages.blocked(&peer));
    pages.misses.lock().unwrap().push(Miss {
        host: peer.host.clone(),
        base: peer.base,
        at: Instant::now(),
    });
    drop(initial);
    pages.reset_network();
    assert_eq!(pages.connected(), None);
    assert!(!pages.blocked(&peer));
    pages.show(&pc);
    let (conn, _urgent) = timeout(CONNECT, accept(&server)).await.unwrap();
    pages.reset_network();
    timeout(Duration::from_secs(1), conn.closed())
        .await
        .unwrap();
}

#[tokio::test]
async fn explicit_native_never_silently_opens_https_and_observes_cancellation() {
    let _guard = installed().await;
    let (silent, pc) = pair();
    let https = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    https.set_nonblocking(true).unwrap();
    pc.set_https_port(https.local_addr().unwrap().port());
    GLOBAL.open(&pc, Policy::Unavailable);
    assert_eq!(GLOBAL.road(), Some("Native unavailable"));
    let first = pc.detached();
    let error = tokio::task::spawn_blocking(move || first.microphone_busy().unwrap_err())
        .await
        .unwrap();
    assert!(error.to_string().contains("native connection"));
    GLOBAL.open(&pc, Policy::Required);
    let cancel = pc.canceller();
    let call = tokio::task::spawn_blocking(move || pc.microphone_busy());
    let _pending = timeout(CONNECT, silent.accept()).await.unwrap();
    cancel.cancel();
    assert!(matches!(
        timeout(CONNECT / 2, call).await.unwrap().unwrap(),
        Err(Error::Cancelled)
    ));
    assert_eq!(
        https.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    GLOBAL.hide();
}

#[tokio::test]
async fn range_requests_stay_on_https_even_in_required_mode() {
    use nightjar_engine::http::{
        page::{Call, Transport},
        transport::{Cancel, Request, Timeouts},
    };

    let pages = Pages::new();
    let (_server, pc) = pair();
    pages.open(&pc, Policy::Unavailable);
    let peer = pc.page_peer().unwrap();
    let request = Request {
        host: &peer.host,
        port: peer.https,
        target: "api/native/v1/library",
        tls: None,
        timeouts: Timeouts {
            connect: CONNECT,
            read: Some(CONNECT),
        },
        body_limit: 1024,
    };
    let cancel = Cancel::default();
    let send = |headers| {
        pages.send(Call {
            peer: pc.page_peer().unwrap(),
            method: "GET",
            request: &request,
            headers,
            body: None,
            cancel: &cancel,
        })
    };
    assert!(matches!(send(&[]), Some(Err(_))));
    assert!(send(&[("Range", "bytes=0-4")]).is_none());
}

#[tokio::test]
async fn cancelling_after_dispatch_does_not_make_a_write_safe_to_repeat() {
    let _guard = installed().await;
    timeout(Duration::from_secs(6), async {
        let (server, pc) = pair();
        GLOBAL.show(&pc);
        let (conn, _urgent) = accept(&server).await;
        let cancel = pc.canceller();
        let worker = tokio::task::spawn_blocking(move || pc.delete_hub_profile("couch", "5"));
        let (s, delete) = request(&conn).await;
        assert_ne!(delete.operation, 0);
        cancel.cancel();
        let error = worker.await.unwrap().unwrap_err();
        assert!(nightjar_engine::http::page::may_have_changed(&error));
        answer_route(s, 200, br#"{"deleted":true,"snapshot_revision":6}"#).await;
        GLOBAL.hide();
    })
    .await
    .unwrap();
}

mod play;
