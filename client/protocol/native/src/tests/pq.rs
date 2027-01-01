//! Exercise rustls's negotiated group and count the real Quinn flights at the
//! minimum MTU. The existing RSA-2048 fixture has the size of a Rubylight identity.
use super::*;
use crate::config::{client_tls, crypto_provider, server_tls};
use rustls::{
    NamedGroup,
    crypto::CryptoProvider,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};

fn rsa_host() -> Identity {
    Identity {
        certificate: CertificateDer::from_pem_slice(include_bytes!(
            "../../../client/tests/fixtures/tls/host.pem"
        ))
        .unwrap(),
        key: PrivateKeyDer::from_pem_slice(include_bytes!(
            "../../../client/tests/fixtures/tls/host.key"
        ))
        .unwrap(),
    }
}

fn configs(
    host: CryptoProvider,
    device: CryptoProvider,
) -> (rustls::ServerConfig, rustls::ClientConfig) {
    let pc = rsa_host();
    let client = identity();
    let mut roots = RootCertStore::empty();
    roots.add(client.certificate.clone()).unwrap();
    let verifier =
        WebPkiClientVerifier::builder_with_provider(Arc::new(roots), Arc::new(host.clone()))
            .build()
            .unwrap();
    let tls = client_tls(client, Some(&pc.certificate), false, device).unwrap();
    (server_tls(pc, verifier, host).unwrap(), tls)
}

fn flight(from: &mut rustls::Connection, to: &mut rustls::Connection) {
    let mut bytes = Vec::new();
    while from.wants_write() {
        assert_ne!(from.write_tls(&mut bytes).unwrap(), 0);
    }
    let mut data = &bytes[..];
    assert!(!data.is_empty());
    while !data.is_empty() {
        assert_ne!(to.read_tls(&mut data).unwrap(), 0);
        to.process_new_packets().unwrap();
    }
}

fn negotiated(host: CryptoProvider, device: CryptoProvider, group: NamedGroup) {
    let (a, b) = configs(host, device);
    let mut server =
        rustls::Connection::Server(rustls::ServerConnection::new(Arc::new(a)).unwrap());
    let mut client = rustls::Connection::Client(
        rustls::ClientConnection::new(Arc::new(b), "localhost".try_into().unwrap()).unwrap(),
    );
    flight(&mut client, &mut server);
    flight(&mut server, &mut client);
    // A HelloRetryRequest here would need a further trip to the host.
    assert!(!client.is_handshaking());
    flight(&mut client, &mut server);
    assert!(!server.is_handshaking());
    for end in [client, server] {
        assert_eq!(end.negotiated_key_exchange_group().unwrap().name(), group);
    }
}

#[test]
fn hybrid_is_first_with_a_classical_share_alongside_it() {
    let preferred = crypto_provider();
    assert_eq!(preferred.kx_groups[0].name(), NamedGroup::X25519MLKEM768);
    assert_eq!(preferred.kx_groups[1].name(), NamedGroup::X25519);
    negotiated(preferred, crypto_provider(), NamedGroup::X25519MLKEM768);
}

#[cfg(feature = "ring")]
#[tokio::test]
async fn either_end_can_still_use_ring_in_one_round_trip() {
    use rustls::crypto::ring::default_provider as ring;
    for (host, device) in [(crypto_provider(), ring()), (ring(), crypto_provider())] {
        negotiated(host.clone(), device.clone(), NamedGroup::X25519);
        let (server, client) = configs(host, device);
        let pc = endpoint(
            udp(),
            Some(config::server_quic(server).unwrap()),
            Arc::new(()),
        )
        .unwrap();
        let mut app = endpoint(udp(), None, Arc::new(())).unwrap();
        app.set_default_client_config(config::client_quic(client).unwrap());
        let (a, b) = timeout(Duration::from_secs(8), connect(&pc, &app))
            .await
            .unwrap();
        a.close(stream::close::DONE);
        b.closed().await;
    }
}

/// The socket calls this once per individual datagram after splitting GRO.
#[derive(Debug, Default)]
struct Received(AtomicUsize);
impl Packets for Received {
    fn punched(&self, _: std::net::SocketAddr) -> Option<(bool, bool)> {
        self.0.fetch_add(1, Ordering::Relaxed);
        None
    }
}
impl Received {
    fn count(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
    async fn wait_for(&self, n: usize) {
        while self.count() < n {
            tokio::task::yield_now().await
        }
        assert_eq!(self.count(), n);
    }
}

async fn loopback(retry: bool) {
    let (a, b) = configs(crypto_provider(), crypto_provider());
    let from_client = Arc::new(Received::default());
    let server = endpoint(
        udp(),
        Some(config::server_quic(a).unwrap()),
        from_client.clone(),
    )
    .unwrap();
    let mut device = endpoint(udp(), None, Arc::new(())).unwrap();
    device.set_default_client_config(config::client_quic(b).unwrap());
    // Hold the final client flight until its handshake completes. Otherwise
    // HANDSHAKE_DONE or a path probe can already be in the socket count.
    let relay = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let pc = server.local_addr().unwrap();
    let app = device.local_addr().unwrap();
    let mut client = device
        .connect(relay.local_addr().unwrap(), "localhost")
        .unwrap();
    let mut packet = [0u8; 2048];
    let mut attempts = 0;
    let mut accepting = loop {
        for _ in 0..2 {
            let (n, peer) = relay.recv_from(&mut packet).await.unwrap();
            assert_eq!(peer, app);
            assert_eq!(n, 1200);
            relay.send_to(&packet[..n], pc).await.unwrap();
        }
        attempts += 1;
        from_client.wait_for(2 * attempts).await;
        let incoming = server.accept().await.unwrap();
        if !retry || incoming.remote_address_validated() {
            break incoming.accept().unwrap();
        }
        assert_eq!(attempts, 1);
        incoming.retry().unwrap();
        assert_eq!(server.open_connections(), 0);
        let (n, peer) = relay.recv_from(&mut packet).await.unwrap();
        assert_eq!(peer, pc);
        relay.send_to(&packet[..n], app).await.unwrap();
    };
    assert_eq!(attempts, 1 + usize::from(retry));
    let mut queued = Vec::new();
    let mut short = Vec::new();
    let mut reply = Vec::new();
    let c = loop {
        tokio::select! {
            biased;
            connected = &mut client => break connected.unwrap(),
            received = relay.recv_from(&mut packet) => {
                let (n,peer) = received.unwrap();
                if peer == app {
                    queued.push(packet[..n].to_vec());
                } else if packet[0] & 0x80 == 0 {
                    // Quinn can send a short-header (1-RTT) datagram already.
                    // Withhold it too, and count it towards the amplification limit.
                    short.push(packet[..n].to_vec());
                } else {
                    reply.push((packet[0] >> 4,n));
                    relay.send_to(&packet[..n],app).await.unwrap();
                }
            }
        }
    };
    assert_eq!(
        reply.len(),
        3,
        "server handshake (header, bytes): {reply:?}"
    );
    assert!(short.len() <= 1);
    let sent =
        reply.iter().map(|(_, n)| n).sum::<usize>() + short.iter().map(Vec::len).sum::<usize>();
    assert!(sent <= 3 * 2 * 1200);
    for data in short {
        relay.send_to(&data, app).await.unwrap();
    }
    for data in queued {
        relay.send_to(&data, pc).await.unwrap();
    }
    let s = loop {
        tokio::select! {
            connected=&mut accepting=>break connected.unwrap(),
            received=relay.recv_from(&mut packet)=>{
                let (n,peer)=received.unwrap();
                relay.send_to(&packet[..n],if peer==pc{app}else{pc}).await.unwrap();
            }
        }
    };
    assert_eq!(server.open_connections(), 1);
    c.close(0u32.into(), b"");
    s.close(0u32.into(), b"");
    server.wait_idle().await;
    assert_eq!(server.open_connections(), 0);
}

#[tokio::test]
async fn two_initials_and_three_server_handshake_datagrams_with_or_without_retry() {
    for retry in [false, true] {
        timeout(Duration::from_secs(8), loopback(retry))
            .await
            .unwrap();
    }
}
