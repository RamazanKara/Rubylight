use super::*;
use tokio_rustls::{
    TlsConnector,
    rustls::{
        client::danger::{ServerCertVerified, ServerCertVerifier},
        pki_types::ServerName,
        sign::{CertifiedKey, SingleCertAndKey},
    },
};
/// Trusts any host: only the host's view of the client is under test.
#[derive(Debug)]
struct AnyHost;
impl ServerCertVerifier for AnyHost {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, Error> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        Ok(HandshakeSignatureValid::assertion())
    }
    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        Ok(HandshakeSignatureValid::assertion())
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}
/// Whether the host completes a handshake with a client that presents
/// `certificate` and signs with `key`, and then sees that certificate.
async fn accepts(
    acceptor: &TlsAcceptor,
    version: &'static rustls::SupportedProtocolVersion,
    certificate: &[u8],
    key: &str,
) -> bool {
    let config = client(version, certificate, key);
    let (near, far) = tokio::io::duplex(1 << 16);
    let host = ServerName::try_from("localhost").unwrap();
    let (_, accepted) = tokio::join!(
        TlsConnector::from(Arc::new(config)).connect(host, near),
        acceptor.accept(far)
    );
    accepted.is_ok_and(|stream| {
        stream
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|chain| chain.first())
            .is_some_and(|presented| presented.as_ref() == certificate)
    })
}
/// A client that presents `certificate`, signs with `key` and trusts
/// any host.
pub(crate) fn client(
    version: &'static rustls::SupportedProtocolVersion,
    certificate: &[u8],
    key: &str,
) -> rustls::ClientConfig {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let key = rustls_pemfile::private_key(&mut key.as_bytes())
        .unwrap()
        .unwrap();
    let key = provider.key_provider.load_private_key(key).unwrap();
    // CertifiedKey::new skips rustls's key check, which refuses v2 too.
    let client = CertifiedKey::new(vec![CertificateDer::from(certificate.to_vec())], key);
    rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[version])
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyHost))
        .with_client_cert_resolver(Arc::new(SingleCertAndKey::from(client)))
}
#[tokio::test]
async fn moonlight_tv_v2_certificate_completes_the_handshake() {
    // Made by moonlight-tv's libgamestream mkcert.c (mbedtls): X.509 v2.
    let certificate = butterpollo_crypto::crypto::certificate_der(include_str!(
        "../../../../core/crypto/testdata/moonlight-tv-client.pem"
    ))
    .unwrap();
    let key = include_str!("../../../../core/crypto/testdata/moonlight-tv-client.key");
    let identity = butterpollo_crypto::crypto::Identity::generate().unwrap();
    let acceptor = acceptor(&identity, true).unwrap();
    for version in [&rustls::version::TLS12, &rustls::version::TLS13] {
        assert!(accepts(&acceptor, version, &certificate, key).await);
        // The signature is still checked: the host's key is the wrong one.
        assert!(!accepts(&acceptor, version, &certificate, &identity.private_pem).await);
    }
}
/// A browser that trusts only the console's root accepts the console at
/// every loopback name it is opened by.
#[tokio::test]
async fn a_client_trusting_the_console_root_accepts_the_console() -> Result<()> {
    let console = butterpollo_crypto::crypto::ConsoleCertificate::generate()?;
    let acceptor = console_acceptor(&console)?;
    let mut roots = rustls::RootCertStore::empty();
    for root in rustls_pemfile::certs(&mut console.root_pem.as_bytes()) {
        roots.add(root?)?;
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let client = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(client));
    for name in ["localhost", "127.0.0.1", "::1"] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let acceptor = acceptor.clone();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await?;
            acceptor.accept(socket).await.map(|_| ())
        });
        let socket = tokio::net::TcpStream::connect(address).await?;
        let name = ServerName::try_from(name)?.to_owned();
        connector.connect(name, socket).await?;
        server.await??;
    }
    // Not a name the console's root may vouch for.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    tokio::spawn(async move {
        if let Ok((socket, _)) = listener.accept().await {
            let _ = acceptor.accept(socket).await;
        }
    });
    let socket = tokio::net::TcpStream::connect(address).await?;
    let name = ServerName::try_from("example.com")?;
    assert!(connector.connect(name, socket).await.is_err());
    Ok(())
}

const QUICK: Limits = Limits {
    connections: 3,
    per_peer: 2,
    header: Duration::from_millis(300),
    body_idle: Duration::from_millis(500),
    write_idle: Duration::from_millis(300),
};
/// A plain listener with `limits`, answering `/` and echoing the length
/// of a `/upload` body.
async fn quick_listener(limits: Limits) -> SocketAddr {
    use axum::routing::{get, post};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = Router::new().route("/", get(|| async { "ok" })).route(
        "/upload",
        post(|body: Bytes| async move { body.len().to_string() }),
    );
    tokio::spawn(serve_listener(listener, router, None, limits));
    address
}
/// Everything the host sends until it closes the connection, or `None`
/// if it still holds it after 3 s.
async fn until_closed(socket: &mut tokio::net::TcpStream) -> Option<String> {
    use tokio::io::AsyncReadExt;
    let mut answer = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), socket.read_to_end(&mut answer))
        .await
        .ok()?
        .ok()?;
    Some(String::from_utf8_lossy(&answer).into_owned())
}

#[tokio::test]
async fn serve_listener_keeps_a_bound_pairing_peer_on_wan_after_registration_ends() {
    use axum::routing::get;
    use rubylight_traverse::host::pairing_source;
    use std::net::Ipv4Addr;
    use tokio::{
        io::AsyncWriteExt,
        net::{TcpListener, TcpSocket},
    };

    let bind =
        std::env::var("RUBYLIGHT_TEST_BIND").map_or(Ipv4Addr::LOCALHOST, |v| v.parse().unwrap());
    let listener = TcpListener::bind((bind, 0)).await.unwrap();
    let target = listener.local_addr().unwrap();
    let router = Router::new().route(
        "/",
        get(|Extension(c): Extension<Connection>| async move {
            assert!(!crate::network::peer_at_home(c.peer, c.local));
            assert!(rubylight_traverse::peers::on_tailnet(c.peer.ip()));
            c.peer.to_string()
        }),
    );
    let server = tokio::spawn(serve_listener(listener, router, None, Limits::LISTENER));

    let alias = Ipv4Addr::new(127, 78, 7, 9);
    let port = pairing_source(bind.into(), alias.into(), 0);
    assert_ne!(port, 0);
    let source = SocketAddr::from((bind, port));
    let socket = TcpSocket::new_v4().unwrap();
    socket.bind(source).unwrap();
    let mut client = socket.connect(target).await.unwrap();
    // Go waits for the real listener's acknowledgement before forwarding.
    let accepted =
        tokio::task::spawn_blocking(move || pairing_source(bind.into(), alias.into(), port))
            .await
            .unwrap();
    assert_eq!(accepted, 1);
    assert!(!crate::network::tunnelled(source));
    client
        .write_all(b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let response = until_closed(&mut client).await.unwrap();
    assert!(response.ends_with(&format!("{alias}:{port}")), "{response}");
    server.abort();
}

#[tokio::test]
async fn silent_slow_and_idle_clients_are_dropped() {
    use tokio::io::AsyncWriteExt;
    let address = quick_listener(QUICK).await;
    // Connects and sends nothing.
    let mut silent = tokio::net::TcpStream::connect(address).await.unwrap();
    assert!(until_closed(&mut silent).await.is_some());
    // Starts its header and never finishes it.
    let mut slow = tokio::net::TcpStream::connect(address).await.unwrap();
    slow.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n")
        .await
        .unwrap();
    assert!(until_closed(&mut slow).await.is_some());
    // Keeps its connection open after an answer, with no next request.
    let mut idle = tokio::net::TcpStream::connect(address).await.unwrap();
    idle.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
        .await
        .unwrap();
    let answer = until_closed(&mut idle).await.expect("idle keep-alive held");
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    // Stalls its upload: the request fails and the connection ends.
    let mut stalled = tokio::net::TcpStream::connect(address).await.unwrap();
    stalled
        .write_all(b"POST /upload HTTP/1.1\r\nHost: x\r\nContent-Length: 10\r\n\r\nab")
        .await
        .unwrap();
    let answer = until_closed(&mut stalled)
        .await
        .expect("stalled upload held");
    assert!(!answer.starts_with("HTTP/1.1 200"), "{answer}");
}

#[tokio::test]
async fn an_upload_that_keeps_sending_outlasts_the_timeouts() {
    use tokio::io::AsyncWriteExt;
    let address = quick_listener(QUICK).await;
    let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
    socket
        .write_all(
            b"POST /upload HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Length: 15\r\n\r\n",
        )
        .await
        .unwrap();
    // Three times the idle limit in all, sending every fifth of it so busy CI
    // scheduling stalls still stay well under `QUICK.body_idle`.
    for _ in 0..15 {
        tokio::time::sleep(QUICK.body_idle / 5).await;
        socket.write_all(b"x").await.unwrap();
    }
    let answer = until_closed(&mut socket).await.unwrap();
    assert!(
        answer.starts_with("HTTP/1.1 200") && answer.ends_with("15"),
        "{answer}"
    );
}

#[tokio::test]
async fn a_connection_over_the_cap_is_closed_at_once() {
    use tokio::io::AsyncReadExt;
    let address = quick_listener(Limits {
        header: Duration::from_secs(30),
        ..QUICK
    })
    .await;
    let held = [
        tokio::net::TcpStream::connect(address).await.unwrap(),
        tokio::net::TcpStream::connect(address).await.unwrap(),
    ];
    // The third from this address is closed without an answer.
    let mut over = tokio::net::TcpStream::connect(address).await.unwrap();
    let mut byte = [0; 1];
    let read = tokio::time::timeout(Duration::from_secs(3), over.read(&mut byte)).await;
    assert!(matches!(read, Ok(Ok(0)) | Ok(Err(_))), "{read:?}");
    // One closing frees its place, once the listener has seen it close: until then a new
    // connection is closed at once, and one that stays open holds a freed place.
    drop(held);
    let give_up = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let mut again = tokio::net::TcpStream::connect(address).await.unwrap();
        if tokio::time::timeout(Duration::from_millis(500), again.read(&mut byte))
            .await
            .is_err()
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < give_up,
            "a freed place was refused"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[test]
fn the_caps_count_per_address_and_in_total() {
    let admission = Admission::new(QUICK);
    let a: IpAddr = "192.168.6.20".parse().unwrap();
    let b: IpAddr = "192.168.6.21".parse().unwrap();
    let first = admission.admit(a).unwrap();
    // The v4-mapped form is the same address.
    let second = admission
        .admit("::ffff:192.168.6.20".parse().unwrap())
        .unwrap();
    assert!(admission.admit(a).is_none(), "over the per-address cap");
    let other = admission.admit(b).unwrap();
    assert!(admission.admit(b).is_none(), "over the listener's cap");
    drop(first);
    assert!(admission.admit(b).is_some());
    drop((second, other));
    assert!(admission.peers.lock().unwrap().is_empty());
}

#[test]
fn ipv6_admission_counts_per_64_prefix() {
    let admission = Admission::new(QUICK);
    let p1: IpAddr = "2001:db8:1:2::10".parse().unwrap();
    let p2: IpAddr = "2001:db8:1:2::20".parse().unwrap();
    let p3: IpAddr = "2001:db8:1:2::30".parse().unwrap();
    let _g1 = admission.admit(p1).unwrap();
    let _g2 = admission.admit(p2).unwrap();
    assert!(
        admission.admit(p3).is_none(),
        "rotating IIDs in the same /64 must hit per_peer limit"
    );
}

#[tokio::test]
async fn timed_write_fails_with_timed_out_when_writer_stalls() {
    use tokio::io::AsyncWriteExt;

    struct PendingWriter;
    impl AsyncWrite for PendingWriter {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            Poll::Pending
        }
        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Pending
        }
        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Pending
        }
    }

    let mut timed = TimedWrite::new(PendingWriter, Duration::from_millis(40));
    let err = timed.write(b"hello").await.unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
}

/// Building the host with the native provider must leave the other listeners
/// offering exactly ring's groups, even with rustls's hybrid preference set.
#[test]
fn https_console_and_work_keep_their_ring_groups() -> Result<()> {
    let f = crate::state::test_support::Fixture::new();
    let console = butterpollo_crypto::crypto::ConsoleCertificate::generate()?;
    let groups = |provider: &rustls::crypto::CryptoProvider| {
        provider
            .kx_groups
            .iter()
            .map(|g| g.name())
            .collect::<Vec<_>>()
    };
    let expected = groups(&rustls::crypto::ring::default_provider());
    for configuration in [
        acceptor(&f.host.identity, true)?.config().clone(),
        acceptor(&f.host.identity, false)?.config().clone(),
        console_acceptor(&console)?.config().clone(),
        work_config(&f.host)?,
    ] {
        assert_eq!(groups(configuration.crypto_provider()), expected);
    }
    Ok(())
}
