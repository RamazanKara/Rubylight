//! Native Play listener. No socket is created until the caller supplies one.

mod admission;
mod device;
mod operations;
mod pairing;
mod route;

use admission::{HANDSHAKES, Limits};
use anyhow::{Context, Result};
use axum::Router;
use butterpollo_stream::{network, state::Shared, tls};
use rubylight_native::{
    Connection, Identity, Packets, endpoint,
    quinn::{Endpoint, Incoming},
    server_config,
    wire::stream::close,
};
use std::{
    net::{SocketAddr, UdpSocket},
    sync::Arc,
    thread,
    time::Duration,
};
use tokio::{runtime::Handle, time::timeout};

pub struct Listener {
    endpoint: Endpoint,
    accept: Option<thread::JoinHandle<()>>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.endpoint.close(close::DONE.into(), b"");
        if let Some(thread) = self.accept.take() {
            let _ = thread.join();
        }
    }
}

struct Service {
    h: Shared,
    router: Router,
    limits: Limits,
    operations: operations::Operations,
    run: [u8; 16],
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
    let config = server_config(identity(&h)?, tls::native_proof())?;
    let endpoint = endpoint(socket, Some(config), packets)?;
    let address = endpoint.local_addr()?;
    let service = Arc::new(Service {
        router,
        h,
        limits: Limits::default(),
        operations: Default::default(),
        run: rand::random(),
    });
    let runtime = Handle::current();
    let listener = endpoint.clone();
    // Initial acceptance (including the first TLS flight) is synchronous in Quinn.
    // Keep that work off the executor that drives established streams and receives packets.
    let accept = thread::Builder::new()
        .name("native-accept".into())
        .spawn(move || {
            runtime.block_on(async move {
                while let Some(incoming) = listener.accept().await {
                    accept_one(&service, address, incoming);
                }
            });
        })?;
    Ok(Listener {
        endpoint,
        accept: Some(accept),
    })
}

fn accept_one(service: &Arc<Service>, mut local: SocketAddr, incoming: Incoming) {
    let peer = incoming.remote_address();
    if let Some(ip) = incoming.local_ip() {
        local.set_ip(ip)
    }
    let pool = &service.limits.handshakes;
    if !incoming.remote_address_validated()
        && (pool.available_permits() <= HANDSHAKES / 2 || !network::peer_at_home(peer, local))
    {
        let _ = incoming.retry();
        return;
    }
    let Ok(permit) = pool.clone().try_acquire_owned() else {
        incoming.ignore();
        return;
    };
    let Ok(connecting) = incoming.accept() else {
        return;
    };
    let service = service.clone();
    tokio::spawn(async move {
        let result = timeout(Duration::from_secs(10), connecting).await;
        drop(permit);
        if let Ok(Ok(connection)) = result
            && let Ok(connection) = Connection::new(connection)
        {
            device::serve(service, local, connection).await;
        }
    });
}

#[cfg(test)]
mod tests;
