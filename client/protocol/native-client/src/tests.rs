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
