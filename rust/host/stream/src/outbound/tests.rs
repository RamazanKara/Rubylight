use super::*;

#[test]
fn desktop_proxy_respects_protocol_and_exceptions() {
    let proxy = |host: &str| {
        proxy_for(
            &format!("https://{host}").parse().unwrap(),
            "http=plain:80;https=secure:3128",
            "<local>;*.internal.test;10.*;skip.test",
            "env.test,192.0.2.0/24",
        )
    };
    assert_eq!(proxy("github.com").as_deref(), Some("http://secure:3128/"));
    for host in [
        "printer",
        "pc.internal.test",
        "10.1.1.2",
        "skip.test",
        "env.test",
        "192.0.2.1",
    ] {
        assert_eq!(proxy(host), None);
    }
    assert_eq!(
        proxy_for(&"https://github.com".parse().unwrap(), "proxy:8080", "", "").as_deref(),
        Some("http://proxy:8080/")
    );
}

// A child owns its environment so the temporary CA never reaches other tests.
#[cfg(target_os = "linux")]
#[test]
fn native_ca_through_connect_proxy() {
    use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        time::Duration,
    };
    if let Ok(expected) = std::env::var("RUBYLIGHT_TEST_PROXY_RESULT") {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let client = crate::updater::client(Duration::from_secs(5)).unwrap();
            let response = client.get("https://updates.invalid/").send().await;
            if expected == "trusted" {
                assert_eq!(response.unwrap().text().await.unwrap(), "ok");
            } else {
                assert!(format!("{:?}", response.unwrap_err()).contains("UnknownIssuer"));
            }
        });
        return;
    }
    let mut ca = CertificateParams::default();
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let key = KeyPair::generate().unwrap();
    let root = ca.self_signed(&key).unwrap();
    let dir = crate::state::test_support::TestFolder::new();
    let file = dir.0.join("proxy-ca.pem");
    std::fs::write(&file, root.pem()).unwrap();
    let leaf_key = KeyPair::generate().unwrap();
    let leaf = CertificateParams::new(vec!["updates.invalid".into()])
        .unwrap()
        .signed_by(&leaf_key, &Issuer::new(ca, key))
        .unwrap();
    let config = std::sync::Arc::new(
        rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![leaf.der().clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(leaf_key.serialize_der()).into(),
        )
        .unwrap(),
    );
    for expected in ["untrusted", "trusted"] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy = format!("http://{}", listener.local_addr().unwrap());
        let config = config.clone();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut lines = BufReader::new(&socket).lines().map(Result::unwrap);
            assert!(
                lines
                    .next()
                    .unwrap()
                    .starts_with("CONNECT updates.invalid:443 ")
            );
            assert!(lines.any(|line| line.is_empty()));
            socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
            let mut tls =
                rustls::StreamOwned::new(rustls::ServerConnection::new(config).unwrap(), socket);
            if expected == "trusted" {
                assert!(
                    BufReader::new(&mut tls)
                        .lines()
                        .any(|line| line.unwrap().is_empty())
                );
                tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                    .unwrap();
            } else {
                assert!(tls.conn.complete_io(&mut tls.sock).is_err());
            }
        });
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.arg("native_ca_through_connect_proxy")
            .env("RUBYLIGHT_TEST_PROXY_RESULT", expected)
            .env("HTTPS_PROXY", proxy)
            .env_remove("https_proxy")
            .env_remove("NO_PROXY")
            .env_remove("no_proxy");
        if expected == "trusted" {
            cmd.env("SSL_CERT_FILE", &file);
        }
        assert!(cmd.status().unwrap().success());
        server.join().unwrap();
    }
}
