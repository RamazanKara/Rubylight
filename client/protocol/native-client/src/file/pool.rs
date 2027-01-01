//! One lazy QUIC runtime for the active page or player. The child has a
//! separate ordinary-priority socket. Only the pinned TLS config is shared.
use super::{Pictures, Route};
use nightjar_engine::{priority::Qos, session::net, stream_settings::StreamLocation};
use rubylight_native::{
    Connection, Stream, endpoint,
    file::File,
    quinn::{ClientConfig, Endpoint},
};
use std::{
    io,
    sync::{Arc, Mutex},
};
use tokio::{
    runtime::{Builder, Handle},
    sync::oneshot,
    time::timeout,
};

pub(super) struct Worker {
    handle: Handle,
    _stop: oneshot::Sender<()>,
}
impl Worker {
    pub fn spawn(owner: &Mutex<Option<Worker>>, parent: &Connection) -> io::Result<Handle> {
        let mut slot = owner.lock().unwrap();
        if let Some(worker) = &*slot {
            return Ok(worker.handle.clone());
        }
        let (stop, closed) = oneshot::channel();
        let parent = parent.clone();
        let runtime = Builder::new_current_thread().enable_all().build()?;
        let handle = runtime.handle().clone();
        std::thread::Builder::new()
            .name("native-files".into())
            .spawn(move || {
                runtime.block_on(async {
                    tokio::select! {_=closed=>{},_=parent.closed()=>{}}
                });
                runtime.shutdown_background();
            })?;
        *slot = Some(Worker {
            handle: handle.clone(),
            _stop: stop,
        });
        Ok(handle)
    }
}
pub(super) struct Child {
    connection: Connection,
    _urgent: Stream,
    _endpoint: Arc<Endpoint>,
}
pub(super) struct Pool {
    pub parent: Connection,
    pub config: ClientConfig,
    pub name: String,
    pub run: [u8; 16],
    pub child: tokio::sync::Mutex<Option<Child>>,
    pub route: Option<Arc<Route>>,
    pub pictures: Option<Arc<Pictures>>,
}
impl Pool {
    fn separate(&self) -> io::Result<(Arc<Endpoint>, u32)> {
        let addr = self.parent.remote_address();
        let local = net::local_address_toward(addr)?;
        let location = if net::is_private(addr.ip()) || addr.ip().is_loopback() {
            StreamLocation::Local
        } else {
            StreamLocation::Remote
        };
        let (udp, buffer) =
            net::bind_udp_sized(local, 4 << 20, Qos::BestEffort, location, false, |_| {})?;
        let separate = Arc::new(endpoint(udp, None, Arc::new(()))?);
        if self
            .route
            .as_ref()
            .is_some_and(|route| !route.files(&separate))
        {
            return Err(io::ErrorKind::NetworkUnreachable.into());
        }
        Ok((separate, buffer.map_or(0, |b| b.granted_kib())))
    }
    async fn connect(&self, ep: &Endpoint) -> io::Result<Connection> {
        let pending = ep
            .connect_with(
                self.config.clone(),
                self.parent.remote_address(),
                &self.name,
            )
            .map_err(io::Error::other)?;
        Connection::new(pending.await?)
    }
    async fn dial(&self) -> io::Result<Child> {
        let attempt = async {
            let (ep, kib) = self.separate()?;
            let conn = self.connect(&ep).await?;
            Ok::<_, io::Error>((ep, kib, conn))
        };
        let (ep, kib, connection) = match timeout(crate::CONNECT, attempt)
            .await
            .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
        {
            Ok(ready) => ready,
            Err(error) => {
                let Some(pictures) = &self.pictures else {
                    return Err(error);
                };
                let ep = Arc::new(pictures.endpoint()?);
                let connection = self.connect(&ep).await?;
                (ep, pictures.kib, connection)
            }
        };
        let urgent = connection
            .bind_bulk_sized(&self.parent, self.run, kib)
            .await?;
        Ok(Child {
            connection,
            _urgent: urgent,
            _endpoint: ep,
        })
    }
    pub async fn open(&self) -> io::Result<(Connection, File)> {
        let mut slot = self.child.lock().await;
        if self.parent.close_reason().is_some() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        if let Some(child) = slot
            .as_ref()
            .filter(|c| c.connection.close_reason().is_none())
        {
            match child.connection.open_file().await {
                Ok(stream) => return Ok((child.connection.clone(), stream)),
                Err(error)
                    if child.connection.close_reason().is_none()
                        || self.parent.close_reason().is_some() =>
                {
                    return Err(error);
                }
                Err(_) => {} // Expired between the check and open. No ROUTE bytes sent.
            }
        }
        *slot = None;
        let child = self.dial().await?;
        let connection = child.connection.clone();
        *slot = Some(child);
        let stream = connection.open_file().await?;
        Ok((connection, stream))
    }
}
