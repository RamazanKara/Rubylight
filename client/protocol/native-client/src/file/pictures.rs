//! On a path limited to the proven picture port, the picture reader keeps
//! exclusive ownership of recv. Forward only QUIC, with a bounded queue and
//! no wait in the video loop. There is deliberately no sound socket here.
use rubylight_native::{
    quinn::{
        AsyncUdpSocket, Endpoint, EndpointConfig, Runtime, TokioRuntime, UdpPoller,
        udp::{RecvMeta, Transmit},
    },
    wire::sort::{self, Packet},
};
use std::{
    io::{self, IoSliceMut},
    net::{SocketAddr, UdpSocket},
    pin::Pin,
    sync::{Arc, Mutex, Weak},
    task::{Context, Poll, ready},
};
use tokio::{runtime::Handle, sync::mpsc};

pub(crate) struct Pictures {
    path: Mutex<Path>,
    forward: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
}
struct Path {
    socket: Option<UdpSocket>,
    kib: u32,
    worker: Option<(Weak<Endpoint>, Handle)>,
}
impl Pictures {
    pub(crate) fn new(socket: Option<&UdpSocket>, kib: u32) -> io::Result<Self> {
        Ok(Self {
            path: Mutex::new(Path {
                socket: socket.map(UdpSocket::try_clone).transpose()?,
                kib,
                worker: None,
            }),
            forward: Mutex::default(),
        })
    }
    // Called after both media paths were proven. A failed file rebind
    // must not roll back a successful media move.
    pub(crate) fn moved(&self, socket: &UdpSocket, kib: u32) {
        let mut path = self.path.lock().unwrap();
        path.socket = socket.try_clone().ok();
        path.kib = kib;
        let Some((weak, handle)) = &path.worker else {
            return;
        };
        let Some(ep) = weak.upgrade() else { return };
        let _worker = handle.enter();
        let result = Self::shared(&path).and_then(|(socket, send)| {
            ep.rebind_abstract(socket)?;
            *self.forward.lock().unwrap() = Some(send);
            Ok(())
        });
        if result.is_err() {
            ep.close(rubylight_native::wire::stream::close::CANCELLED.into(), &[]);
        }
    }
    pub(crate) fn forward(&self, bytes: &[u8]) -> bool {
        if sort::listening(bytes) != Some(Packet::Quic) {
            return false;
        }
        if let Some(tx) = self.forward.lock().unwrap().as_ref()
            && let Ok(permit) = tx.try_reserve()
        {
            permit.send(bytes.to_vec());
        }
        true
    }
    fn shared(path: &Path) -> io::Result<(Arc<Shared>, mpsc::Sender<Vec<u8>>)> {
        let socket = path.socket.as_ref().ok_or(io::ErrorKind::NotConnected)?;
        let (send, recv) = mpsc::channel(256);
        Ok((
            Arc::new(Shared {
                peer: socket.peer_addr()?,
                write: TokioRuntime.wrap_udp_socket(socket.try_clone()?)?,
                recv: Mutex::new(recv),
            }),
            send,
        ))
    }
    pub(super) fn endpoint(&self) -> io::Result<(Arc<Endpoint>, u32)> {
        let mut path = self.path.lock().unwrap();
        let (socket, send) = Self::shared(&path)?;
        let mut config = EndpointConfig::default();
        config.grease_quic_bit(false);
        let endpoint = Arc::new(Endpoint::new_with_abstract_socket(
            config,
            None,
            socket,
            Arc::new(TokioRuntime),
        )?);
        path.worker = Some((Arc::downgrade(&endpoint), Handle::current()));
        *self.forward.lock().unwrap() = Some(send);
        Ok((endpoint, path.kib))
    }
}

#[derive(Debug)]
struct Shared {
    peer: SocketAddr,
    write: Arc<dyn AsyncUdpSocket>,
    recv: Mutex<mpsc::Receiver<Vec<u8>>>,
}
impl AsyncUdpSocket for Shared {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.write.clone().create_io_poller()
    }
    fn try_send(&self, tx: &Transmit<'_>) -> io::Result<()> {
        if tx.destination != self.peer {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.write.try_send(tx)
    }
    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.write.local_addr()
    }
    fn may_fragment(&self) -> bool {
        self.write.may_fragment()
    }
    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let mut recv = self.recv.lock().unwrap();
        loop {
            let Some(bytes) = ready!(recv.poll_recv(cx)) else {
                return Poll::Ready(Err(io::ErrorKind::NotConnected.into()));
            };
            let Some(out) = bufs[0].get_mut(..bytes.len()) else {
                continue;
            };
            out.copy_from_slice(&bytes);
            meta[0] = RecvMeta {
                addr: self.peer,
                len: bytes.len(),
                stride: bytes.len(),
                ..Default::default()
            };
            return Poll::Ready(Ok(1));
        }
    }
}
