//! Play uses fresh certificate proofs on every connection. Only first pairing omits the host pin.
use crate::wire::ALPN;
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use quinn::{AckFrequencyConfig, ClientConfig, ServerConfig, TransportConfig};
use rustls::{
    CertificateError, DigitallySignedStruct, Error, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, SubjectPublicKeyInfoDer, UnixTime},
    server::danger::ClientCertVerifier,
    sign::{CertifiedKey, SingleCertAndKey},
};
use std::{io, sync::Arc, time::Duration};

/// Choose locally. The host can run other TLS services on ring in the same process.
pub(super) fn crypto_provider() -> rustls::crypto::CryptoProvider {
    #[cfg(feature = "pq")]
    {
        rustls::crypto::aws_lc_rs::default_provider()
    }
    #[cfg(not(feature = "pq"))]
    {
        rustls::crypto::ring::default_provider()
    }
}

pub struct Identity {
    pub certificate: CertificateDer<'static>,
    pub key: PrivateKeyDer<'static>,
}

fn transport(client: bool) -> TransportConfig {
    let mut t = TransportConfig::default();
    t.max_concurrent_uni_streams(0u32.into())
        .max_concurrent_bidi_streams(2u32.into()) // urgent and one request before pairing
        .stream_receive_window((256u32 << 10).into())
        .receive_window((512u32 << 10).into())
        .send_window(2 << 20)
        .max_idle_timeout(Some(quinn::VarInt::from_u32(25_000).into()))
        .keep_alive_interval(Some(Duration::from_secs(5)))
        .min_mtu(1200)
        .initial_mtu(1200)
        .datagram_receive_buffer_size(None);
    if client {
        let mut ack = AckFrequencyConfig::default();
        ack.max_ack_delay(Some(Duration::from_millis(2)));
        t.ack_frequency_config(Some(ack));
    }
    t
}

/// Use the same stream and MTU limits when installing a server congestion controller.
pub fn server_transport() -> TransportConfig {
    transport(false)
}

pub fn server_config(
    identity: Identity,
    proof: Arc<dyn ClientCertVerifier>,
) -> io::Result<ServerConfig> {
    server_quic(server_tls(identity, proof, crypto_provider())?)
}

pub(super) fn server_quic(tls: rustls::ServerConfig) -> io::Result<ServerConfig> {
    let crypto = QuicServerConfig::try_from(tls).map_err(io::Error::other)?;
    let mut config = ServerConfig::with_crypto(Arc::new(crypto));
    config
        .transport_config(Arc::new(server_transport()))
        .max_incoming(64)
        .incoming_buffer_size(64 << 10)
        .incoming_buffer_size_total(4 << 20);
    Ok(config)
}

pub(super) fn server_tls(
    identity: Identity,
    proof: Arc<dyn ClientCertVerifier>,
    provider: rustls::crypto::CryptoProvider,
) -> io::Result<rustls::ServerConfig> {
    if !proof.offer_client_auth() || !proof.client_auth_mandatory() {
        return Err(io::Error::other("client certificate proof required"));
    }
    let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(io::Error::other)?
        .with_client_cert_verifier(proof)
        .with_single_cert(vec![identity.certificate], identity.key)
        .map_err(io::Error::other)?;
    tls.alpn_protocols = vec![ALPN.to_vec()];
    tls.send_tls13_tickets = 0;
    tls.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
    tls.max_early_data_size = 0;
    Ok(tls)
}

pub fn client_transport() -> TransportConfig {
    transport(true)
}

/// Supply the saved certificate as DER. Use None only for first pairing, then verify both
/// PAKE confirmations before saving Connection::peer_certificate and connecting afresh.
pub fn client_config(
    identity: Identity,
    pin: Option<&[u8]>,
    prefer_chacha: bool,
) -> io::Result<ClientConfig> {
    client_quic(client_tls(identity, pin, prefer_chacha, crypto_provider())?)
}

pub(super) fn client_quic(tls: rustls::ClientConfig) -> io::Result<ClientConfig> {
    let crypto = QuicClientConfig::try_from(tls).map_err(io::Error::other)?;
    let mut config = ClientConfig::new(Arc::new(crypto));
    config.transport_config(Arc::new(transport(true)));
    Ok(config)
}

pub(super) fn client_tls(
    identity: Identity,
    pin: Option<&[u8]>,
    prefer_chacha: bool,
    mut provider: rustls::crypto::CryptoProvider,
) -> io::Result<rustls::ClientConfig> {
    if prefer_chacha {
        provider
            .cipher_suites
            .sort_by_key(|s| s.suite() != rustls::CipherSuite::TLS13_CHACHA20_POLY1305_SHA256);
    }
    let verifier = HostProof(
        pin.map(key)
            .transpose()
            .map_err(io::Error::other)?
            .map(Vec::from),
    );
    // A migrated device can still hold an X.509 v2 identity. rustls's usual
    // certificate/key consistency check accepts v3 only. Compare the same SPKI
    // against the signing key for a v2 identity, leaving the v3 path unchanged.
    let old = rubylight_protocol::der::parse_certificate(&identity.certificate)
        .is_some_and(|c| c.version == 2);
    let provider = Arc::new(provider);
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(io::Error::other)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier));
    let mut tls = if old {
        let signing = provider
            .key_provider
            .load_private_key(identity.key)
            .map_err(io::Error::other)?;
        let spki = key(&identity.certificate).map_err(io::Error::other)?;
        if signing.public_key().as_deref() != Some(spki) {
            return Err(io::Error::other("device key differs from certificate"));
        }
        let cert = CertifiedKey::new(vec![identity.certificate], signing);
        builder.with_client_cert_resolver(Arc::new(SingleCertAndKey::from(cert)))
    } else {
        builder
            .with_client_auth_cert(vec![identity.certificate], identity.key)
            .map_err(io::Error::other)?
    };
    tls.alpn_protocols = vec![ALPN.to_vec()];
    tls.resumption = rustls::client::Resumption::disabled();
    tls.enable_early_data = false;
    Ok(tls)
}

// Migrations may retain the key in another certificate, including X.509 v2.
fn key(der: &[u8]) -> Result<&[u8], Error> {
    if der.len() > 16384 {
        return Err(CertificateError::BadEncoding.into());
    }
    rubylight_protocol::der::parse_certificate(der)
        .map(|cert| cert.spki)
        .ok_or_else(|| CertificateError::BadEncoding.into())
}

#[derive(Debug)]
struct HostProof(Option<Vec<u8>>);

impl ServerCertVerifier for HostProof {
    fn verify_server_cert(
        &self,
        end: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let presented = key(end)?;
        if self.0.as_deref().is_some_and(|pin| pin != presented) {
            return Err(CertificateError::ApplicationVerificationFailure.into());
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General("TLS 1.3 required".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls13_signature_with_raw_key(
            message,
            &SubjectPublicKeyInfoDer::from(key(cert)?),
            signature,
            &crypto_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        crypto_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn handshake_without_a_device_certificate_is_rejected() {
        let (server, mut client) = crate::tests::pair(false);
        let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(crypto_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(HostProof(None)))
            .with_no_client_auth();
        tls.alpn_protocols = vec![ALPN.to_vec()];
        client.set_default_client_config(ClientConfig::new(Arc::new(
            QuicClientConfig::try_from(tls).unwrap(),
        )));
        let connecting = client
            .connect(server.local_addr().unwrap(), "localhost")
            .unwrap();
        let (host, _client) =
            tokio::join!(async { server.accept().await.unwrap().await }, connecting);
        assert!(host.is_err());
    }

    #[tokio::test]
    async fn a_resumption_capable_peer_receives_no_ticket_and_must_prove_its_key_again() {
        use crate::{
            tests::{connect, endpoints, identity},
            wire::stream,
        };
        use rustls::client::{ClientSessionMemoryCache, ClientSessionStore, Resumption};
        let device = identity();
        let same = Identity {
            certificate: device.certificate.clone(),
            key: device.key.clone_key(),
        };
        let (server, mut client) = endpoints(false, same, Arc::new(()), Arc::new(()));
        let cache = Arc::new(ClientSessionMemoryCache::new(8));
        let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(crypto_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(HostProof(None)))
            .with_client_auth_cert(vec![device.certificate], device.key)
            .unwrap();
        tls.alpn_protocols = vec![ALPN.to_vec()];
        tls.resumption = Resumption::store(cache.clone());
        tls.enable_early_data = true;
        client.set_default_client_config(ClientConfig::new(Arc::new(
            QuicClientConfig::try_from(tls).unwrap(),
        )));
        for _ in 0..2 {
            let (host, device) = connect(&server, &client).await;
            // Deliver post-handshake data before inspecting the client's ticket store.
            let _state = host.open(stream::STATE).await.unwrap();
            assert_eq!(device.accept().await.unwrap().kind(), stream::STATE);
            assert!(
                cache
                    .take_tls13_ticket(&ServerName::try_from("localhost").unwrap())
                    .is_none()
            );
            device.close(stream::close::DONE);
            host.closed().await;
        }
    }
}
