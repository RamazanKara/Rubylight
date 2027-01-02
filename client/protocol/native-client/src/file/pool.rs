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
                let (ep, kib) = pictures.endpoint()?;
                let connection = self.connect(&ep).await?;
                (ep, kib, connection)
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
        let cached = slot
            .as_ref()
            .filter(|c| c.connection.close_reason().is_none())
            .map(|c| c.connection.clone());
        let parent = &self.parent;
        open_cached(
            cached.is_some(),
            || async {
                let conn = cached.as_ref().unwrap();
                let stream = conn.open_file().await?;
                Ok((conn.clone(), stream))
            },
            || cached.as_ref().is_some_and(|c| c.close_reason().is_some()),
            || parent.close_reason().is_some(),
            || async {
                *slot = None;
                let child = self.dial().await?;
                let connection = child.connection.clone();
                *slot = Some(child);
                let stream = connection.open_file().await?;
                Ok((connection, stream))
            },
        )
        .await
    }
}

async fn open_cached<T, Fut, Dial, DialFut>(
    has_cached: bool,
    try_cached: impl FnOnce() -> Fut,
    child_closed: impl Fn() -> bool,
    parent_closed: impl Fn() -> bool,
    dial: Dial,
) -> io::Result<T>
where
    Fut: std::future::Future<Output = io::Result<T>>,
    Dial: FnOnce() -> DialFut,
    DialFut: std::future::Future<Output = io::Result<T>>,
{
    if has_cached {
        match try_cached().await {
            Ok(ready) => return Ok(ready),
            Err(error) if !child_closed() || parent_closed() => return Err(error),
            Err(_) => {} // Expired between the check and open. No ROUTE bytes sent.
        }
    }
    dial().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    #[tokio::test]
    async fn cached_child_retries_once_when_child_closes_during_open() {
        // 1. Cached child closes during open_file() while parent is open -> redials once.
        let child_closed = AtomicBool::new(false);
        let dials = AtomicUsize::new(0);
        let got = open_cached(
            true,
            || async {
                child_closed.store(true, Ordering::Relaxed);
                Err::<u32, _>(io::ErrorKind::ConnectionReset.into())
            },
            || child_closed.load(Ordering::Relaxed),
            || false,
            || async {
                dials.fetch_add(1, Ordering::Relaxed);
                Ok(42)
            },
        )
        .await
        .unwrap();
        assert_eq!(got, 42);
        assert_eq!(dials.load(Ordering::Relaxed), 1);

        // 2. Cached child fails while still open -> returns error without redialing.
        let dials = AtomicUsize::new(0);
        let err = open_cached(
            true,
            || async { Err::<u32, _>(io::ErrorKind::WouldBlock.into()) },
            || false,
            || false,
            || async {
                dials.fetch_add(1, Ordering::Relaxed);
                Ok(1)
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(dials.load(Ordering::Relaxed), 0);

        // 3. Cached child closes AND parent also closed -> returns error without redialing.
        let dials = AtomicUsize::new(0);
        let err = open_cached(
            true,
            || async { Err::<u32, _>(io::ErrorKind::ConnectionReset.into()) },
            || true,
            || true,
            || async {
                dials.fetch_add(1, Ordering::Relaxed);
                Ok(1)
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::ConnectionReset);
        assert_eq!(dials.load(Ordering::Relaxed), 0);
    }
}
