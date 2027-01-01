//! Exercise the real certificate proof, socket and stream framing on loopback alone.
use super::*;
use nightjar_engine::http::{
    HostClient,
    identity::tests::{fixture, fixture_host},
};
use rubylight_native::server_config;
use rustls::{RootCertStore, server::WebPkiClientVerifier};

fn pair() -> (Endpoint, HostClient) {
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
    let server = endpoint(
        UdpSocket::bind("127.0.0.1:0").unwrap(),
        Some(server_config(identity(&host), verifier).unwrap()),
        Arc::new(()),
    )
    .unwrap();
    let port = server.local_addr().unwrap().port();
    let pc = HostClient::new("127.0.0.1", port.checked_add(5).unwrap(), Arc::new(client))
        .unwrap()
        .with_https_port(port);
    pc.pin_server_certificate_der(Some(host.certificate_der().to_vec()));
    (server, pc)
}

async fn accept(server: &Endpoint) -> (Connection, Stream) {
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
            run: [1; 16],
            ..Default::default()
        }
        .encode_into(&mut buf)
    );
    stream.write_record(&buf).await.unwrap();
    conn.paired();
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
                pc.add_to_library("game").unwrap_err().http_status(),
                Some(403)
            );
            pc.add_to_library("game").unwrap_err()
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
        assert_eq!(post.body, br#"{"game_id":"game"}"#);
        assert_ne!(post.operation, 0);
        answer_route(s, 403, b"{}").await;
        let (_s, lost) = request(&conn).await;
        assert_ne!(post.operation, lost.operation);
        conn.close(close::AGAIN);
        let (next, _urgent) = accept(&server).await;
        for status in [202, 404] {
            let (s, check) = request(&next).await;
            assert_eq!(check.method, method::OPERATION);
            assert_eq!(check.operation, lost.operation);
            assert_eq!(check.json, b"{}");
            s.answer(
                method::OPERATION,
                &Answer {
                    status,
                    json: b"{}".to_vec(),
                    body: vec![],
                },
            )
            .await
            .unwrap();
        }
        let (s, refresh) = request(&next).await;
        let route = RouteRequest::decode(&refresh.json).unwrap();
        assert_eq!(route.verb, "GET");
        assert!(route.target.starts_with("/api/native/v1/library?uniqueid="));
        answer_route(s, 200, b"{}").await;
        assert!(matches!(worker.await.unwrap(), Error::Io(e) if e.kind() == io::ErrorKind::Other));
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
        let call = tokio::task::spawn_blocking(move || pc.add_to_library("game"));
        let socket = listener.accept().await.unwrap().0.into_std().unwrap();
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
            while !request.ends_with(br#"{"game_id":"game"}"#) {
                let mut bytes = [0; 2048];
                let len = https.read(&mut bytes).unwrap();
                assert!(len > 0 && request.len() < 4096);
                request.extend_from_slice(&bytes[..len]);
            }
            assert!(request.starts_with(b"POST /api/native/v1/library/add?"));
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
