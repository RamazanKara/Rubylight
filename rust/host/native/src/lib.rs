//! Native Play listener and admission for sockets supplied by other transports.

mod admission;
mod bulk;
mod device;
mod launch;
mod media;
mod operations;
mod pairing;
mod play;
pub use play::start_play;
mod publisher;
mod push;
mod route;

#[cfg(test)]
use admission::HANDSHAKES;
use admission::Limits;
use anyhow::{Context, Result};
use axum::Router;
use butterpollo_stream::{network, state::Shared, tls};
use rubylight_native::{
    Connection, Identity, Packets, endpoint,
    quinn::{Endpoint, Incoming, ServerConfig},
    server_config,
    wire::stream::close,
};
use std::{
    net::{SocketAddr, UdpSocket},
    sync::Arc,
    thread,
    time::Duration,
};
use tokio::{runtime::Handle, sync::watch, time::timeout};

pub struct Listener {
    endpoint: Endpoint,
    service: Arc<Service>,
    #[cfg(test)]
    handshakes: Arc<tokio::sync::Semaphore>,
    accept: Option<thread::JoinHandle<()>>,
}

impl Listener {
    #[cfg(feature = "test-support")]
    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.endpoint.local_addr()
    }

    fn stop(&self) {
        self.endpoint.close(close::DONE.into(), b"");
        self.service.stopping.send_replace(true);
        self.service.sessions.expire(true);
    }

    /// Tell clients and stop accepting immediately. Only the drain needs to be
    /// awaited, so a silent peer cannot delay restoring displays at sign-out.
    pub fn shutdown(self) -> impl Future<Output = ()> {
        let notified = butterpollo_stream::session_return::switching()
            && self.service.sessions.notify_session_switch();
        if !notified {
            self.stop();
        }
        async move {
            if notified {
                let _ = timeout(Duration::from_millis(600), self.endpoint.wait_idle()).await;
                self.stop();
            }
            self.drain().await;
        }
    }

    async fn drain(mut self) {
        let accept = self.accept.take();
        let drain = async {
            if let Some(thread) = accept {
                let _ = tokio::task::spawn_blocking(move || thread.join()).await;
            }
            self.service.stopping.closed().await;
            self.endpoint.wait_idle().await;
        };
        let _ = timeout(Duration::from_secs(2), drain).await;
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Service {
    // Includes operations which may outlive the connection that started them.
    fn spawn<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
    ) -> tokio::task::JoinHandle<Option<T>> {
        let mut stop = self.stopping.subscribe();
        tokio::spawn(async move {
            tokio::select! {
                biased;
                _=stop.wait_for(|stopping| *stopping)=>None,
                result=work=>Some(result),
            }
        })
    }
}

struct Service {
    stopping: watch::Sender<bool>,
    h: Shared,
    router: Router,
    limits: Limits,
    parents: bulk::Parents,
    operations: operations::Operations,
    publisher: publisher::Publisher,
    run: [u8; 16],
    hub: Option<Arc<media::Hub>>,
    server_config: Option<(ServerConfig, Duration)>,
    pipeline: Option<Arc<butterpollo_stream::stream::Media>>,
    sessions: media::Book,
}

/// No socket, feature or new behavior while the rollout gate is closed.
pub fn configured_port(h: &Shared, base: u16) -> Option<u16> {
    use rubylight_protocol::native_ports;
    if native_ports::ENABLED && h.config.read().unwrap().native_connection() {
        native_ports::play_port(base)
    } else {
        None
    }
}

fn identity(h: &Shared) -> Result<Identity> {
    Ok(Identity {
        certificate: h.identity.der.clone().into(),
        key: rustls_pemfile::private_key(&mut h.identity.private_pem.as_bytes())?
            .context("missing host key")?,
    })
}

/// The socket owner supplies its packet policy (including proof on a punched socket).
/// Keep the returned listener alive for as long as this endpoint is enabled.
pub fn listen(
    h: Shared,
    socket: UdpSocket,
    packets: Arc<dyn Packets>,
    router: Router,
) -> Result<Listener> {
    listen_on(h, socket, packets, router, false, None)
}

/// Loopback Play listener for interop tests, keeping `native_ports::ENABLED` off.
#[cfg(feature = "test-support")]
pub fn listen_play(
    h: Shared,
    socket: UdpSocket,
    router: Router,
    pipeline: Arc<butterpollo_stream::stream::Media>,
) -> Result<Listener> {
    anyhow::ensure!(socket.local_addr()?.ip().is_loopback());
    listen_on(h, socket, Arc::new(()), router, false, Some(pipeline))
}

fn listen_on(
    h: Shared,
    socket: UdpSocket,
    packets: Arc<dyn Packets>,
    router: Router,
    play: bool,
    pipeline: Option<Arc<butterpollo_stream::stream::Media>>,
) -> Result<Listener> {
    let mut config = server_config(identity(&h)?, tls::native_proof())?;
    let hub = (rubylight_protocol::native_ports::ENABLED
        || cfg!(any(test, feature = "test-support")) && socket.local_addr()?.ip().is_loopback())
    .then(|| media::Hub::new(&socket, packets.clone()))
    .transpose()?;
    let (packets, per_connection): (Arc<dyn Packets>, Option<(ServerConfig, Duration)>) = match &hub
    {
        Some(hub) => {
            // A muted microphone or a paused display may have no datagrams.
            // Allow at least three chances to receive a QUIC acknowledgement.
            let timeout = butterpollo_stream::network::ping_timeout(&h.config.read().unwrap());
            let keep_alive = (timeout / 3).min(Duration::from_secs(5));
            config.transport_config(hub_transport(keep_alive));
            (hub.clone(), Some((config.clone(), keep_alive)))
        }
        None => (packets, None),
    };
    let endpoint = endpoint(socket, Some(config), packets)?;
    let address = endpoint.local_addr()?;
    let service = Arc::new(Service {
        stopping: watch::channel(false).0,
        router,
        h,
        limits: Limits::default(),
        parents: Default::default(),
        operations: Default::default(),
        publisher: Default::default(),
        run: rand::random(),
        hub,
        server_config: per_connection,
        pipeline,
        sessions: Default::default(),
    });
    #[cfg(test)]
    let handshakes = service.limits.handshakes.clone();
    let owner = service.clone();
    let runtime = Handle::current();
    let listener = endpoint.clone();
    // Initial acceptance (including the first TLS flight) is synchronous in Quinn.
    // Keep that work off the executor that drives established streams and receives packets.
    let (ready, started) = std::sync::mpsc::channel();
    let accept = thread::Builder::new()
        .name("native-accept".into())
        .spawn(move || {
            let _listening =
                play.then(|| play::Listening::ready(service.h.clone(), address.port()));
            let _ = ready.send(());
            runtime.block_on(async move {
                while let Some(incoming) = listener.accept().await {
                    accept_one(&service, address, incoming);
                }
            });
        })?;
    started
        .recv()
        .context("the native accept thread stopped during startup")?;
    owner.spawn(publisher::maintain(owner.clone()));
    Ok(Listener {
        service: owner,
        endpoint,
        #[cfg(test)]
        handshakes,
        accept: Some(accept),
    })
}

fn canonical(mut address: SocketAddr) -> SocketAddr {
    address.set_ip(address.ip().to_canonical());
    address
}

fn local_address(
    mut bound: SocketAddr,
    destination: Option<std::net::IpAddr>,
    peer: SocketAddr,
) -> std::io::Result<SocketAddr> {
    if let Some(ip) = destination {
        bound.set_ip(ip);
    }
    if bound.ip().is_unspecified() {
        // A UDP connect asks the OS for the route without sending any packet.
        let probe = UdpSocket::bind(if peer.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        })?;
        probe.connect(peer)?;
        bound.set_ip(probe.local_addr()?.ip());
    }
    Ok(canonical(bound))
}

fn hub_transport(keep_alive: Duration) -> Arc<rubylight_native::quinn::TransportConfig> {
    let mut transport = rubylight_native::server_transport();
    transport.keep_alive_interval(Some(keep_alive));
    let mut ack = rubylight_native::quinn::AckFrequencyConfig::default();
    ack.max_ack_delay(Some(Duration::from_millis(2)));
    transport.ack_frequency_config(Some(ack));
    transport.congestion_controller_factory(Arc::new(media::window::Factory::new()));
    Arc::new(transport)
}

fn accept_one(service: &Arc<Service>, bound: SocketAddr, incoming: Incoming) {
    let source = canonical(incoming.remote_address());
    let peer = network::udp_peer(source);
    let Ok(local) = local_address(bound, incoming.local_ip(), source) else {
        incoming.ignore();
        return;
    };
    let group = service.limits.group(peer.ip());
    let pool = &service.limits.handshakes;
    if !incoming.remote_address_validated()
        && (service.limits.needs_retry(&group) || !network::peer_at_home(peer, local))
    {
        let _ = incoming.retry();
        return;
    }
    let Ok(group_permit) = group.try_acquire_owned() else {
        incoming.ignore();
        return;
    };
    let Ok(permit) = pool.clone().try_acquire_owned() else {
        incoming.ignore();
        return;
    };
    let connecting = if let Some((base, keep_alive)) = &service.server_config {
        let mut config = base.clone();
        config.transport_config(hub_transport(*keep_alive));
        incoming.accept_with(Arc::new(config))
    } else {
        incoming.accept()
    };
    let Ok(connecting) = connecting else {
        return;
    };
    let owner = service.clone();
    service.spawn(async move {
        let result = timeout(Duration::from_secs(10), connecting).await;
        drop((permit, group_permit));
        if let Ok(Ok(connection)) = result
            && let Ok(connection) = Connection::new(connection)
        {
            device::serve(owner, local, connection).await;
        }
    });
}

#[cfg(test)]
mod tests;
