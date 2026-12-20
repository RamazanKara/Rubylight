//! The HTTP and HTTPS listeners: connection limits, timeouts, and the client certificate a
//! device proves it holds.
//!
//! Adapted on 2026-12-19 from `rust/host/stream/src/tls.rs` and `network/peer_throttle.rs` of
//! Rubylight, by RamazanKara <https://github.com/RamazanKara/Rubylight>, GPL-3.0-only.

use crate::{config::DataFolder, lock};
use anyhow::{Context as _, Result};
use axum::{Extension, Router};
use butterpollo_crypto::crypto::{self, ConsoleCertificate, Identity};
use hyper::server::conn::http1;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use rustls::{
    CertificateError, DigitallySignedStruct, DistinguishedName, Error, PeerMisbehaved,
    SignatureScheme,
    client::danger::HandshakeSignatureValid,
    pki_types::{CertificateDer, SubjectPublicKeyInfoDer, UnixTime},
    server::danger::{ClientCertVerified, ClientCertVerifier},
};
use std::{
    collections::HashMap,
    future::Future,
    io,
    net::{IpAddr, Ipv6Addr, SocketAddr},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::{OwnedSemaphorePermit, Semaphore},
};
use tokio_rustls::TlsAcceptor;

/// Connections a listener serves at once.
pub(crate) const CONNECTIONS: usize = 512;
/// Connections one address may hold at once.
pub(crate) const PER_PEER: usize = 64;
/// A request's header must arrive within this; it also ends an idle keep-alive connection.
const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// A reply must make progress within this.
const WRITE_IDLE: Duration = Duration::from_secs(30);
/// Pause after a failed accept, such as when no file descriptor is left.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

/// The connection a request came on, with canonical addresses.
#[derive(Clone)]
pub(crate) struct Connection {
    pub(crate) peer: SocketAddr,
    pub(crate) local: SocketAddr,
    /// The certificate (DER) whose key the client proved to hold. Over HTTPS only.
    pub(crate) certificate: Option<Vec<u8>>,
}

/// What counts as one peer: an IPv4 address, or an IPv6 /64, because one device rotates
/// through many addresses of its /64.
pub(crate) fn peer_group(peer: IpAddr) -> IpAddr {
    match peer.to_canonical() {
        IpAddr::V6(v6) => IpAddr::V6(Ipv6Addr::from(u128::from(v6) & (u128::MAX << 64))),
        v4 => v4,
    }
}

/// TLS proves the client holds the key of the certificate it shows, whoever signed it. That is
/// not permission: the handlers look the certificate up among the paired devices.
#[derive(Debug)]
struct ClientProof {
    provider: Arc<rustls::crypto::CryptoProvider>,
}

/// rustls's own signature checks take only X.509 v3 certificates. Some Moonlight clients send
/// v2; the signature needs only the public key, which any version carries.
fn client_key<'a>(
    certificate: &'a CertificateDer<'_>,
) -> Result<SubjectPublicKeyInfoDer<'a>, Error> {
    crypto::subject_public_key_info(certificate)
        .map(SubjectPublicKeyInfoDer::from)
        .map_err(|_| CertificateError::BadEncoding.into())
}

impl ClientCertVerifier for ClientProof {
    fn client_auth_mandatory(&self) -> bool {
        false
    }

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        if end.is_empty() || end.len() > 16384 {
            return Err(Error::General("invalid client certificate size".into()));
        }
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let (_, algorithms) = self
            .provider
            .signature_verification_algorithms
            .mapping
            .iter()
            .find(|(scheme, _)| *scheme == signature.scheme)
            .ok_or(PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme)?;
        let spki = client_key(cert)?;
        let key = webpki::RawPublicKeyEntity::try_from(&spki)
            .map_err(|_| Error::from(CertificateError::BadEncoding))?;
        // A TLS 1.2 ECDSA scheme leaves the curve open, as in rustls.
        for algorithm in *algorithms {
            match key.verify_signature(*algorithm, message, signature.signature()) {
                Ok(()) => return Ok(HandshakeSignatureValid::assertion()),
                Err(webpki::Error::UnsupportedSignatureAlgorithmForPublicKeyContext(_)) => {}
                Err(_) => break,
            }
        }
        Err(CertificateError::BadSignature.into())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls13_signature_with_raw_key(
            message,
            &client_key(cert)?,
            signature,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub(crate) fn acceptor(identity: &Identity) -> Result<TlsAcceptor> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let key = rustls_pemfile::private_key(&mut identity.private_pem.as_bytes())?
        .context("empty server private key")?;
    let config = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?
        .with_client_cert_verifier(Arc::new(ClientProof { provider }))
        .with_single_cert(vec![CertificateDer::from(identity.der.clone())], key)?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

/// For the admin page, whose browsers show no certificate. Its own certificate is for this PC's
/// local name, so browsers warn once.
pub(crate) fn admin_acceptor(folder: &DataFolder) -> Result<TlsAcceptor> {
    let saved = ConsoleCertificate::load(&folder.file("admin"))
        .context("could not open the admin page's certificate")?;
    let chain = rustls_pemfile::certs(&mut saved.chain_pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .context("the admin page's certificate")?;
    let key = rustls_pemfile::private_key(&mut saved.key_pem.as_bytes())?
        .context("empty admin page key")?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(chain, key)?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

pub(crate) async fn listen(bind: IpAddr, port: u16) -> Result<TcpListener> {
    let address = SocketAddr::new(bind, port);
    TcpListener::bind(address)
        .await
        .with_context(|| format!("could not listen on {address}"))
}

/// Serves `listener` for good: over TLS with an acceptor, plain HTTP without.
pub(crate) async fn serve(listener: TcpListener, router: Router, acceptor: Option<TlsAcceptor>) {
    let admission = Admission::default();
    loop {
        let (socket, peer) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(error) => {
                tracing::warn!(%error, "accepting a connection failed; retrying");
                tokio::time::sleep(ACCEPT_RETRY).await;
                continue;
            }
        };
        let Some(admitted) = admission.admit(peer.ip()) else {
            tracing::debug!(%peer, "closed a connection over the limit");
            continue;
        };
        let (router, acceptor) = (router.clone(), acceptor.clone());
        tokio::spawn(async move {
            let _admitted = admitted;
            if let Err(error) = serve_connection(socket, peer, router, acceptor).await {
                tracing::debug!(%peer, %error, "connection ended early");
            }
        });
    }
}

async fn serve_connection(
    socket: TcpStream,
    peer: SocketAddr,
    router: Router,
    acceptor: Option<TlsAcceptor>,
) -> Result<()> {
    socket.set_nodelay(true)?;
    let mut connection = Connection {
        peer: canonical(peer),
        local: canonical(socket.local_addr()?),
        certificate: None,
    };
    let Some(acceptor) = acceptor else {
        return serve_http(socket, router, connection).await;
    };
    let stream = tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(socket)).await??;
    connection.certificate = stream
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|chain| chain.first())
        .map(|certificate| certificate.to_vec());
    serve_http(stream, router, connection).await
}

async fn serve_http<S>(stream: S, router: Router, connection: Connection) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    // HTTP/1 only, as Moonlight clients use. Only the admin page reads request
    // bodies, with its own limits.
    http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_TIMEOUT)
        .serve_connection(
            TokioIo::new(TimedWrite {
                inner: stream,
                waiting: None,
            }),
            TowerToHyperService::new(router.layer(Extension(connection))),
        )
        .await?;
    Ok(())
}

fn canonical(address: SocketAddr) -> SocketAddr {
    SocketAddr::new(address.ip().to_canonical(), address.port())
}

/// The listener's connection limits: a connection holds one [`Admitted`] until it ends.
pub(crate) struct Admission {
    connections: Arc<Semaphore>,
    peers: Arc<Mutex<HashMap<IpAddr, usize>>>,
}

impl Default for Admission {
    fn default() -> Self {
        Self {
            connections: Arc::new(Semaphore::new(CONNECTIONS)),
            peers: Arc::default(),
        }
    }
}

pub(crate) struct Admitted {
    _permit: OwnedSemaphorePermit,
    peer: IpAddr,
    peers: Arc<Mutex<HashMap<IpAddr, usize>>>,
}

impl Admission {
    /// `None` when the listener, or `peer`, already holds every connection it may.
    pub(crate) fn admit(&self, peer: IpAddr) -> Option<Admitted> {
        let permit = self.connections.clone().try_acquire_owned().ok()?;
        let peer = peer_group(peer);
        let mut peers = lock(&self.peers);
        let held = peers.entry(peer).or_default();
        if *held >= PER_PEER {
            return None;
        }
        *held += 1;
        Some(Admitted {
            _permit: permit,
            peer,
            peers: self.peers.clone(),
        })
    }
}

impl Drop for Admitted {
    fn drop(&mut self) {
        let mut peers = lock(&self.peers);
        if let Some(held) = peers.get_mut(&self.peer) {
            *held -= 1;
            if *held == 0 {
                peers.remove(&self.peer);
            }
        }
    }
}

/// A stream whose writes fail once the client has taken nothing for [`WRITE_IDLE`].
struct TimedWrite<S> {
    inner: S,
    waiting: Option<Pin<Box<tokio::time::Sleep>>>,
}

impl<S: Unpin> TimedWrite<S> {
    fn poll_timed<T>(
        &mut self,
        cx: &mut Context<'_>,
        poll: impl FnOnce(Pin<&mut S>, &mut Context<'_>) -> Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        if let Poll::Ready(result) = poll(Pin::new(&mut self.inner), cx) {
            self.waiting = None;
            return Poll::Ready(result);
        }
        let waiting = self
            .waiting
            .get_or_insert_with(|| Box::pin(tokio::time::sleep(WRITE_IDLE)));
        if waiting.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(io::ErrorKind::TimedOut.into()));
        }
        Poll::Pending
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for TimedWrite<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for TimedWrite<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.poll_timed(cx, |inner, cx| inner.poll_write(cx, buf))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.poll_timed(cx, |inner, cx| inner.poll_flush(cx))
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.poll_timed(cx, |inner, cx| inner.poll_shutdown(cx))
    }
}

#[cfg(test)]
mod properties {
    use super::peer_group;
    use proptest::prelude::*;
    use std::net::{IpAddr, Ipv6Addr};

    proptest! {
        /// Grouping is idempotent, and every address of one /64 lands in the same group.
        #[test]
        fn peer_group_is_stable(bits in any::<u128>(), other in any::<u64>()) {
            let address = IpAddr::V6(Ipv6Addr::from(bits));
            let group = peer_group(address);
            prop_assert_eq!(peer_group(group), group);
            let sibling = (bits & (u128::MAX << 64)) | u128::from(other);
            prop_assume!(address.to_canonical().is_ipv6());
            let sibling = IpAddr::V6(Ipv6Addr::from(sibling));
            if sibling.to_canonical().is_ipv6() {
                prop_assert_eq!(peer_group(sibling), group);
            }
        }
    }
}
