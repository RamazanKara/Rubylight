//! One paired PC page per app. Its worker owns the socket, including during the handshake.
//! Repeated UI frames do not restart a failed or expired connection. Returning to the page does.

use nightjar_engine::http::{Client, ClientIdentity, transport::Host};
use rubylight_native::{
    Connection, Identity, Stream, client_config, endpoint,
    quinn::Endpoint,
    wire::{
        self,
        hello::{ClientHello, HostHello, cipher, role},
        record::{self, Urgent},
        stream::{self, close},
    },
};
use std::{
    io,
    net::{SocketAddr, UdpSocket},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{runtime::Builder, sync::oneshot, time::timeout};

const CONNECT: Duration = Duration::from_secs(2);
const PAGE_LIMIT: Duration = Duration::from_secs(5 * 60);

/// Only a matching HTTP client can use the page. A changed pin, address, device or screen
/// means a fresh handshake, even when the displayed PC name did not change.
struct Target {
    host: Host,
    base: u16,
    https: u16,
    pin: Vec<u8>,
    device: Vec<u8>,
    second: bool,
}

impl Target {
    fn from_client<P>(pc: &Client<P>) -> Option<Self> {
        Some(Self {
            host: pc.host.clone(),
            base: pc.http_port,
            https: pc.https_port_cached(),
            pin: pc.server_certificate_der()?,
            device: pc.identity()?.certificate_der().to_vec(),
            second: pc.second_screen,
        })
    }

    fn matches<P>(&self, pc: &Client<P>) -> bool {
        self.host == pc.host
            && self.base == pc.http_port
            && self.https == pc.https_port_cached()
            && self.second == pc.second_screen
            && pc
                .identity()
                .is_some_and(|id| id.certificate_der() == self.device)
            && pc.server_certificate_der().as_deref() == Some(&self.pin)
    }

    async fn address(&self) -> io::Result<SocketAddr> {
        let port = self
            .base
            .checked_sub(5)
            .filter(|n| *n != 0)
            .ok_or(io::ErrorKind::InvalidInput)?;
        let mut addr = tokio::net::lookup_host((self.host.name.as_str(), port))
            .await?
            .next()
            .ok_or(io::ErrorKind::AddrNotAvailable)?;
        if let SocketAddr::V6(v6) = &mut addr {
            v6.set_scope_id(self.host.scope_id);
        }
        Ok(addr)
    }
}

fn identity(id: &ClientIdentity) -> Identity {
    Identity {
        certificate: id.certificate_der().to_vec().into(),
        key: rustls::pki_types::PrivatePkcs8KeyDer::from(id.private_key_pkcs8().to_vec()).into(),
    }
}

struct Page {
    target: Arc<Target>,
    // Dropping the sender also cancels DNS, connect and the hello.
    _stop: oneshot::Sender<()>,
}

#[derive(Default)]
pub struct Pages(Mutex<Option<Page>>);

impl Pages {
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }

    pub fn hide(&self) {
        self.0.lock().unwrap().take();
    }

    pub fn show<P>(&self, pc: &Client<P>) {
        let mut page = self.0.lock().unwrap();
        if page.as_ref().is_some_and(|p| p.target.matches(pc)) {
            return;
        }
        page.take();
        let (Some(target), Some(device)) = (Target::from_client(pc), pc.identity()) else {
            return;
        };
        let target = Arc::new(target);
        let remote = target.clone();
        let device = identity(device);
        let (stop, closed) = oneshot::channel();
        if std::thread::Builder::new()
            .name("host-page".into())
            .spawn(move || {
                if let Ok(runtime) = Builder::new_current_thread().enable_all().build() {
                    runtime.block_on(run(remote, device, closed));
                    runtime.shutdown_background();
                }
            })
            .is_ok()
        {
            *page = Some(Page {
                target,
                _stop: stop,
            });
        }
    }
}

async fn run(target: Arc<Target>, device: Identity, mut closed: oneshot::Receiver<()>) {
    let (endpoint, connection, mut urgent) = tokio::select! {
        _ = &mut closed => return,
        result = timeout(CONNECT, handshake(&target, device)) => match result {
            Ok(Ok(ready)) => ready,
            _ => return,
        }
    };
    tokio::select! {
        _ = &mut closed => (),
        _ = tokio::time::sleep(PAGE_LIMIT) => (),
        _ = connection.closed() => (),
        _ = control(&mut urgent) => (),
    }
    connection.close(close::DONE);
    // Let Quinn put the close on the wire before shutting the worker down.
    let _ = timeout(Duration::from_millis(500), endpoint.wait_idle()).await;
}

async fn handshake(
    target: &Target,
    device: Identity,
) -> io::Result<(Endpoint, Connection, Stream)> {
    let addr = target.address().await?;
    let socket = if addr.ip().is_loopback() {
        UdpSocket::bind((addr.ip(), 0))?
    } else {
        UdpSocket::bind(if addr.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        })?
    };
    let endpoint = endpoint(socket, None, Arc::new(()))?;
    let chacha = rubylight_wire::aead_media::current_target_prefers_chacha20();
    let config = client_config(device, Some(&target.pin), chacha)?;
    let pending = endpoint
        .connect_with(config, addr, &target.host.name)
        .map_err(io::Error::other)?;
    let connection = Connection::new(pending.await?)?;
    let mut urgent = connection.open(stream::URGENT).await?;
    let hello = ClientHello {
        version: wire::VERSION,
        role: role::PLAY,
        ciphers: cipher::AES_128_GCM | cipher::CHACHA20_POLY1305,
        fastest: if chacha {
            cipher::CHACHA20_POLY1305
        } else {
            cipher::AES_128_GCM
        },
        block_shards: wire::picture::WANTED_SHARDS,
        ..Default::default()
    };
    let mut buf = Vec::new();
    if !hello.encode_into(&mut buf) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    urgent.write_record(&buf).await?;
    HostHello::decode(urgent.read_record(&mut buf).await?)
        .filter(|reply| reply.version == wire::VERSION)
        .ok_or(io::ErrorKind::InvalidData)?;
    connection.paired();
    Ok((endpoint, connection, urgent))
}

async fn control(stream: &mut Stream) -> io::Result<()> {
    let mut buf = Vec::new();
    loop {
        let incoming = stream.read_record(&mut buf).await?;
        if incoming.kind == record::kind::REVOKE {
            return Ok(());
        }
        if incoming.kind & record::ACTION != 0 {
            let refusal = Urgent::Refused {
                kind: incoming.kind,
                reason: record::reason::UNKNOWN,
            };
            let mut out = Vec::new();
            refusal.encode_into(&mut out);
            stream.write_record(&out).await?;
        }
    }
}

#[cfg(test)]
mod tests;
