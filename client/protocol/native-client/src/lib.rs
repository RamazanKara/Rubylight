//! One paired PC page per app. Its worker owns the socket, including during the handshake.
//! Repeated UI frames do not restart a failed or expired connection. Returning to the page does.

mod file;
pub mod input;
pub mod media;
pub mod play;
mod push;
mod route;
use nightjar_engine::http::{Client, ClientIdentity, page::Peer, transport};
use route::{Link, Live};
use rubylight_native::{
    Connection, Identity, Stream, client_config, endpoint,
    quinn::{ConnectionError, Endpoint},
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
    time::{Duration, Instant},
};
use tokio::{runtime::Builder, sync::oneshot, time::timeout};

const CONNECT: Duration = Duration::from_secs(2);
const PAGE_LIMIT: Duration = Duration::from_secs(5 * 60);

async fn addresses(target: &Peer) -> io::Result<Vec<SocketAddr>> {
    let port = target
        .base
        .checked_sub(5)
        .filter(|n| *n != 0)
        .ok_or(io::ErrorKind::InvalidInput)?;
    let mut all: Vec<_> = tokio::net::lookup_host((target.host.name.as_str(), port))
        .await?
        .collect();
    for addr in &mut all {
        if let SocketAddr::V6(v6) = addr
            && target.host.scope_id != 0
        {
            v6.set_scope_id(target.host.scope_id);
        }
    }
    Ok(transport::interleave_address_families(&all))
}

fn identity(id: &ClientIdentity) -> Identity {
    Identity {
        certificate: id.certificate_der().to_vec().into(),
        key: rustls_pki_types::PrivatePkcs8KeyDer::from(id.private_key_pkcs8().to_vec()).into(),
    }
}

/// Only an explicit Native selection may wait for a connection.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    Automatic,
    Required,
    Unavailable,
}

struct Page {
    policy: Policy,
    target: Arc<Peer>,
    link: Arc<Link>,
    // Dropping the sender also cancels DNS, connect and the hello.
    stop: Option<oneshot::Sender<()>>,
}

impl Drop for Page {
    fn drop(&mut self) {
        if self.stop.is_some() {
            self.link.close();
        }
    }
}

#[derive(Default)]
pub struct Pages {
    page: Mutex<Option<Page>>,
    misses: Mutex<Vec<Miss>>,
}

struct Miss {
    host: transport::Host,
    base: u16,
    at: Instant,
}

const RETRY_AFTER: Duration = Duration::from_secs(10 * 60);

impl Pages {
    pub const fn new() -> Self {
        Self {
            page: Mutex::new(None),
            misses: Mutex::new(Vec::new()),
        }
    }

    pub fn hide(&self) {
        self.retire(&mut self.page.lock().unwrap());
    }

    pub fn reset_network(&self) {
        let mut page = self.page.lock().unwrap();
        page.take();
        self.misses.lock().unwrap().clear();
    }

    fn retire(&self, page: &mut Option<Page>) {
        let Some(mut old) = page.take() else { return };
        old.link.detach();
        let _ = old.stop.take().unwrap().send(());
        if let Some(&at) = old.link.timed_out.get() {
            let mut misses = self.misses.lock().unwrap();
            if misses.len() == 64 {
                misses.remove(0);
            }
            misses.push(Miss {
                host: old.target.host.clone(),
                base: old.target.base,
                at,
            });
        }
    }

    fn blocked(&self, target: &Peer) -> bool {
        let mut misses = self.misses.lock().unwrap();
        misses.retain(|m| m.at.elapsed() < RETRY_AFTER);
        misses
            .iter()
            .any(|m| m.host == target.host && m.base == target.base)
    }

    pub fn show<P>(&self, pc: &Client<P>) {
        self.open(pc, Policy::Automatic);
    }

    pub fn open<P>(&self, pc: &Client<P>, policy: Policy) {
        let mut page = self.page.lock().unwrap();
        let peer = pc.page_peer();
        if page
            .as_ref()
            .is_some_and(|p| p.policy == policy && Some(&*p.target) == peer.as_ref())
        {
            return;
        }
        self.retire(&mut page);
        let (Some(target), Some(device)) = (peer, pc.identity()) else {
            return;
        };
        let target = Arc::new(target);
        let link = Arc::new(Link::default());
        let (stop, closed) = oneshot::channel();
        *page = Some(Page {
            target: target.clone(),
            policy,
            link: link.clone(),
            stop: Some(stop),
        });
        if policy == Policy::Unavailable || self.blocked(&target) {
            link.close();
            return;
        }
        let worker = link.clone();
        let device = identity(device);
        if std::thread::Builder::new()
            .name("host-page".into())
            .spawn(move || {
                if let Ok(runtime) = Builder::new_current_thread().enable_all().build() {
                    runtime.block_on(run(target, device, closed, &worker));
                    runtime.shutdown_background();
                }
                worker.close();
            })
            .is_err()
        {
            link.close();
        }
    }
}

async fn run(target: Arc<Peer>, device: Identity, mut closed: oneshot::Receiver<()>, link: &Link) {
    let until = tokio::time::Instant::now() + PAGE_LIMIT;
    let mut previous: Option<([u8; 16], push::Revisions)> = None;
    loop {
        let (endpoint, connection, mut urgent, run, config) = tokio::select! {
            _ = &mut closed => return,
            _ = tokio::time::sleep_until(until) => return,
            result = timeout(CONNECT, handshake(&target, &device)) => match result {
                Ok(Ok(ready)) => ready,
                Err(_) => {
                    let _ = link.timed_out.set(Instant::now());
                    return;
                }
                Ok(Err(_)) => return,
            }
        };
        let push = Arc::new(push::Push::new(target.second));
        // Carry only the revision numbers across a reconnect to the same PC run.
        // Even an equal revision needs a fresh body under the current permissions.
        let revisions = previous
            .as_ref()
            .filter(|(id, _)| *id == run)
            .map(|(_, revisions)| revisions.clone())
            .unwrap_or_default();
        let listener = tokio::spawn(push.clone().listen(
            connection.clone(),
            target.clone(),
            revisions.clone(),
        ));
        let (files, mut drained) = file::register(target.clone(), None, config, &connection, run);
        link.ready(Arc::new(Live {
            push,
            connection: connection.clone(),
            runtime: tokio::runtime::Handle::current(),
            run,
        }));
        let retry = tokio::select! {
            biased;
            _ = async {
                tokio::select!{
                    result=&mut closed=>if result.is_err(){return;},
                    _=tokio::time::sleep_until(until)=>{},
                }
                // Stop dispatching new work first. Existing calls, including
                // queued ones, hold the transport until their I/O returns.
                drop(files);
                let _=drained.changed().await;
            } => false,
            error = connection.closed() => retryable(error),
            result = control(&mut urgent) => result.is_err()
                && connection.close_reason().is_some_and(retryable),
        };
        listener.abort();
        // One new handshake on loss or AGAIN. Do not reconnect to a revoked device or
        // keep waking a PC that has gone away.
        if retry && previous.is_none() && link.reconnect() {
            previous = Some((run, revisions));
            continue;
        }
        link.close();
        connection.close(close::DONE);
        let _ = timeout(Duration::from_millis(500), endpoint.wait_idle()).await;
        return;
    }
}

fn retryable(error: ConnectionError) -> bool {
    match error {
        ConnectionError::ApplicationClosed(e) => e.error_code == close::AGAIN.into(),
        ConnectionError::LocallyClosed => false,
        _ => true,
    }
}

async fn handshake(target: &Peer, device: &Identity) -> io::Result<Ready> {
    let device = Identity {
        certificate: device.certificate.clone(),
        key: device.key.clone_key(),
    };
    let config = client_config(
        device,
        Some(&target.pin),
        rubylight_wire::aead_media::current_target_prefers_chacha20(),
    )?;
    race(&target.host, addresses(target).await?, config).await
}

type Ready = (
    Endpoint,
    Connection,
    Stream,
    [u8; 16],
    rubylight_native::quinn::ClientConfig,
);

// A timer for "now" can still sleep until the next Windows clock tick.
// Only the stagger between outstanding attempts needs a timer.
async fn wait_for_attempt(next: tokio::time::Instant) {
    if next > tokio::time::Instant::now() {
        tokio::time::sleep_until(next).await;
    }
}

// Start the other family after the same stagger as HTTPS. A fast error
// advances immediately. Dropping the set cancels every losing handshake.
async fn race(
    host: &transport::Host,
    addresses: Vec<SocketAddr>,
    config: rubylight_native::quinn::ClientConfig,
) -> io::Result<Ready> {
    let mut attempts = tokio::task::JoinSet::new();
    let mut addresses = addresses.into_iter();
    let mut last = io::ErrorKind::AddrNotAvailable.into();
    let mut next = tokio::time::Instant::now();
    loop {
        tokio::select! {
            result = attempts.join_next(), if !attempts.is_empty() => {
                match result.unwrap().map_err(io::Error::other)? {
                    Ok(ready) => return Ok(ready),
                    Err(error) => { last = error; next = tokio::time::Instant::now(); }
                }
            },
            _ = wait_for_attempt(next), if addresses.len() > 0 => {
                let addr = addresses.next().unwrap();
                let name = transport::tls_server_name(host, addr).to_str().into_owned();
                attempts.spawn(connect(addr, name, config.clone()));
                next = tokio::time::Instant::now() + transport::HAPPY_EYEBALLS_DELAY;
            }
            else => return Err(last),
        }
    }
}

async fn connect(
    addr: SocketAddr,
    name: String,
    config: rubylight_native::quinn::ClientConfig,
) -> io::Result<Ready> {
    let socket = if addr.ip().is_loopback() {
        UdpSocket::bind((addr.ip(), 0))?
    } else {
        UdpSocket::bind(if addr.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        })?
    };
    let mut endpoint = endpoint(socket, None, Arc::new(()))?;
    let chacha = rubylight_wire::aead_media::current_target_prefers_chacha20();
    endpoint.set_default_client_config(config.clone());
    let pending = endpoint.connect(addr, &name).map_err(io::Error::other)?;
    let connection = Connection::new(pending.await?)?;
    let (urgent, reply) = greet(
        &connection,
        ClientHello {
            version: wire::VERSION,
            role: role::PLAY,
            ciphers: cipher::AES_128_GCM | cipher::CHACHA20_POLY1305,
            fastest: if chacha {
                cipher::CHACHA20_POLY1305
            } else {
                cipher::AES_128_GCM
            },
            ..Default::default()
        },
    )
    .await?;
    Ok((endpoint, connection, urgent, reply.run, config))
}

async fn greet(connection: &Connection, hello: ClientHello) -> io::Result<(Stream, HostHello)> {
    let mut urgent = connection.open(stream::URGENT).await?;
    let mut buf = Vec::new();
    if !hello.encode_into(&mut buf) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    urgent.write_record(&buf).await?;
    let reply = HostHello::decode(urgent.read_record(&mut buf).await?)
        .filter(|reply| reply.version == wire::VERSION)
        .ok_or(io::ErrorKind::InvalidData)?;
    if reply.run == [0; 16] {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    connection.paired();
    Ok((urgent, reply))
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
