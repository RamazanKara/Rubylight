//! Loopback only. Both drivers use the real packet sorter, including for the handshake.
use super::*;
use quinn::Endpoint;
use rustls::{RootCertStore, server::WebPkiClientVerifier};
use std::{
    io,
    net::UdpSocket,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::time::timeout;
use wire::{
    hello::{ClientHello, HostHello},
    route::{RouteAnswer, RouteRequest},
    stream::{self, method},
};

pub(super) fn identity() -> Identity {
    let c = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    Identity {
        certificate: c.cert.der().clone(),
        key: rustls::pki_types::PrivatePkcs8KeyDer::from(c.signing_key.serialize_der()).into(),
    }
}

fn udp() -> UdpSocket {
    UdpSocket::bind("127.0.0.1:0").unwrap()
}

pub(super) fn pair(wrong_pin: bool) -> (Endpoint, Endpoint) {
    endpoints(wrong_pin, identity(), Arc::new(()), Arc::new(()))
}

pub(super) fn endpoints(
    wrong_pin: bool,
    client: Identity,
    inbound: Arc<dyn Packets>,
    outbound: Arc<dyn Packets>,
) -> (Endpoint, Endpoint) {
    let host = identity();
    let mut roots = RootCertStore::empty();
    roots.add(client.certificate.clone()).unwrap();
    let verifier = WebPkiClientVerifier::builder_with_provider(
        Arc::new(roots),
        Arc::new(config::crypto_provider()),
    )
    .build()
    .unwrap();
    let pin = if wrong_pin {
        identity().certificate
    } else {
        host.certificate.clone()
    };
    let server = endpoint(udp(), Some(server_config(host, verifier).unwrap()), inbound).unwrap();
    let mut e = endpoint(udp(), None, outbound).unwrap();
    e.set_default_client_config(client_config(client, Some(&pin), true).unwrap());
    (server, e)
}

pub(super) async fn connect(server: &Endpoint, client: &Endpoint) -> (Connection, Connection) {
    let pending = client
        .connect(server.local_addr().unwrap(), "localhost")
        .unwrap();
    let pending = match pending.into_0rtt() {
        Ok(_) => panic!("early data enabled"),
        Err(p) => p,
    };
    let (a, b) = tokio::join!(async { server.accept().await.unwrap().await }, pending);
    (
        Connection::new(a.unwrap()).unwrap(),
        Connection::new(b.unwrap()).unwrap(),
    )
}

#[tokio::test]
async fn fresh_proof_on_reconnect_and_both_stream_directions() {
    timeout(Duration::from_secs(8), async {
        let (server, client) = pair(false);
        for _ in 0..2 {
            let (h, c) = connect(&server, &client).await;
            let mut s = c.open(stream::URGENT).await.unwrap();
            let hello = ClientHello {
                version: wire::VERSION,
                ..Default::default()
            };
            let mut bytes = vec![];
            assert!(hello.encode_into(&mut bytes));
            s.write_record(&bytes).await.unwrap();
            let mut t = h.accept().await.unwrap();
            assert_eq!(t.kind(), stream::URGENT);
            assert_eq!(
                ClientHello::decode(t.read_record(&mut bytes).await.unwrap()),
                Some(hello)
            );
            bytes.clear();
            let reply = HostHello {
                version: wire::VERSION,
                ..Default::default()
            };
            assert!(reply.encode_into(&mut bytes));
            t.write_record(&bytes).await.unwrap();
            assert_eq!(
                HostHello::decode(s.read_record(&mut bytes).await.unwrap()),
                Some(reply)
            );
            let (mut client_key, mut host_key) = ([0; 32], [0; 32]);
            c.export_media(b"tested context", &mut client_key).unwrap();
            h.export_media(b"tested context", &mut host_key).unwrap();
            assert!(client_key == host_key);
            let (mut read, _write) = s.split_urgent().unwrap();
            let (_read, mut write) = t.split_urgent().unwrap();
            bytes.clear();
            let ready = wire::record::Urgent::TrackReady {
                track: 1,
                epoch: 1,
                picture: 1,
                format: 0,
            };
            assert!(ready.encode_into(&mut bytes));
            write.write_record(&bytes).await.unwrap();
            assert_eq!(
                wire::record::Urgent::decode(read.read_record(&mut bytes).await.unwrap()),
                Some(ready)
            );
            let route = RouteRequest {
                verb: "POST".into(),
                target: "/api/example".into(),
                bytes: 3,
                ..Default::default()
            };
            let request = Request {
                method: method::ROUTE,
                operation: 7,
                json: route.encode().unwrap().into_bytes(),
                body: vec![0, 255, 1],
            };
            let answer = Answer {
                status: 200,
                json: RouteAnswer {
                    bytes: 3,
                    ..Default::default()
                }
                .encode()
                .unwrap()
                .into_bytes(),
                body: request.body.clone(),
            };
            let (got, ()) = tokio::join!(c.request(&request, 3), async {
                let mut stream = h.accept().await.unwrap();
                assert_eq!(stream.read_request(|_, _| Ok(3)).await.unwrap(), request);
                stream.answer(method::ROUTE, &answer).await.unwrap();
            });
            assert_eq!(got.unwrap(), answer);
            c.close(stream::close::DONE);
            h.closed().await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn wrong_pinned_key_is_refused() {
    let (server, client) = pair(true);
    let result = timeout(Duration::from_secs(5), async {
        let conn = client
            .connect(server.local_addr().unwrap(), "localhost")
            .unwrap();
        let (_, c) = tokio::join!(async { server.accept().await.unwrap().await }, conn);
        c
    })
    .await
    .unwrap();
    assert!(result.is_err());
}

#[derive(Debug, Default)]
struct Counter(AtomicUsize);
impl Packets for Counter {
    fn receive(&self, _: std::net::SocketAddr, kind: wire::sort::Packet, _: &mut [u8]) {
        assert_eq!(kind, wire::sort::Packet::Ours);
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[tokio::test]
async fn a8_is_delivered_outside_quinn() -> io::Result<()> {
    let count = Arc::new(Counter::default());
    let server = endpoint(udp(), None, count.clone())?;
    let sender = udp();
    sender.send_to(&[0; 64], server.local_addr()?)?;
    sender.send_to(&[wire::datagram::MAGIC; 64], server.local_addr()?)?;
    timeout(Duration::from_secs(2), async {
        while count.0.load(Ordering::Relaxed) == 0 {
            tokio::task::yield_now().await
        }
    })
    .await
    .unwrap();
    assert_eq!(count.0.load(Ordering::Relaxed), 1);
    Ok(())
}

#[derive(Debug, Default)]
struct Unproven(AtomicUsize);
impl Packets for Unproven {
    fn punched(&self, _: std::net::SocketAddr) -> Option<(bool, bool)> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Some((false, false))
    }
    fn receive(&self, _: std::net::SocketAddr, _: wire::sort::Packet, _: &mut [u8]) {
        panic!("unproven address reached the packet handler")
    }
}

#[tokio::test]
async fn first_packets_from_a_stranger_on_a_punched_socket_get_no_reply() {
    let incoming = Arc::new(Unproven::default());
    let replies = Arc::new(Unproven::default());
    let (server, client) = endpoints(false, identity(), incoming.clone(), replies.clone());
    let address = server.local_addr().unwrap();
    // Real Quinn Initials, with both sides observing what reaches their socket.
    let connections: Vec<_> = (0..100)
        .map(|_| client.connect(address, "localhost").unwrap())
        .collect();
    timeout(Duration::from_secs(4), async {
        while incoming.0.load(Ordering::Relaxed) < 50 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(
        timeout(Duration::from_millis(250), server.accept())
            .await
            .is_err()
    );
    assert_eq!(replies.0.load(Ordering::Relaxed), 0);
    drop(connections);
}

#[cfg(feature = "pq")]
mod pq;

#[test]
fn shared_der_reader_extracts_the_signing_key_and_rejects_truncation_or_tail() {
    use rubylight_protocol::der::parse_certificate;
    let id = identity();
    let cert = &id.certificate;
    let signing = config::crypto_provider()
        .key_provider
        .load_private_key(id.key)
        .unwrap();
    let parts = parse_certificate(cert).unwrap();
    assert_eq!(parts.version, 3);
    assert_eq!(Some(parts.spki), signing.public_key().as_deref());
    for end in 0..cert.len() {
        assert!(parse_certificate(&cert[..end]).is_none());
    }
    assert!(parse_certificate(&[cert.as_ref(), &[0]].concat()).is_none());
}
