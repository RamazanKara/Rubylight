//! Split receive offload batches before recognition. Only QUIC bytes reach Quinn.
use crate::wire::sort::{self, Packet};
use quinn::{
    AsyncUdpSocket, Endpoint, EndpointConfig, Runtime, ServerConfig, TokioRuntime, UdpPoller,
    udp::{RecvMeta, Transmit},
};
use std::{
    fmt::Debug,
    io::{self, IoSliceMut},
    net::{SocketAddr, UdpSocket},
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
};

/// These hooks run in the endpoint driver. Never wait here. A punched socket must supply
/// its live (address proven, directory answer awaited) decision for each packet.
pub trait Packets: Debug + Send + Sync + 'static {
    fn punched(&self, _from: SocketAddr) -> Option<(bool, bool)> {
        None
    }
    /// One nonblocking send. A Play connection can charge QUIC traffic under
    /// the same send lock as media. Forward directly before admission.
    fn try_send(&self, socket: &dyn AsyncUdpSocket, transmit: &Transmit<'_>) -> io::Result<()> {
        socket.try_send(transmit)
    }
    fn receive(&self, _from: SocketAddr, _kind: Packet, _bytes: &mut [u8]) {}
}
impl Packets for () {}

type KeptSocket = (Arc<dyn AsyncUdpSocket>, Arc<dyn Packets>);

/// Keeps a committed path receiving while a superseding migration probes
/// a third socket, without spending a second QUIC CID to restore first.
#[derive(Debug)]
pub struct Fallback {
    active: AtomicBool,
    socket: Mutex<Option<KeptSocket>>,
}

impl Fallback {
    /// Disable fallback reads lock-free and drop the retained socket handle.
    pub fn stop(&self) {
        self.active.store(false, Ordering::Release);
        *self.socket.lock().unwrap() = None;
    }
}

#[derive(Debug)]
struct Socket {
    inner: Arc<dyn AsyncUdpSocket>,
    packets: Arc<dyn Packets>,
    fallback: Option<Arc<Fallback>>,
}

pub fn endpoint(
    socket: UdpSocket,
    server: Option<ServerConfig>,
    packets: Arc<dyn Packets>,
) -> io::Result<Endpoint> {
    socket.set_nonblocking(true)?;
    let inner = TokioRuntime.wrap_udp_socket(socket)?;
    let mut config = EndpointConfig::default();
    config.grease_quic_bit(false);
    Endpoint::new_with_abstract_socket(
        config,
        server,
        Arc::new(Socket {
            inner,
            packets,
            fallback: None,
        }),
        Arc::new(TokioRuntime),
    )
}

/// Keep the same discriminator on every new socket, including Quinn's
/// previous socket during the drain after a rebind.
pub fn rebind(endpoint: &Endpoint, socket: UdpSocket, packets: Arc<dyn Packets>) -> io::Result<()> {
    socket.set_nonblocking(true)?;
    let inner = TokioRuntime.wrap_udp_socket(socket)?;
    endpoint.rebind_abstract(Arc::new(Socket {
        inner,
        packets,
        fallback: None,
    }))
}

/// Rebind to `socket` while also draining incoming packets on `keep_socket`
/// until the returned [`Fallback`] is stopped.
pub fn rebind_keeping(
    endpoint: &Endpoint,
    socket: UdpSocket,
    packets: Arc<dyn Packets>,
    keep_socket: UdpSocket,
    keep_packets: Arc<dyn Packets>,
) -> io::Result<Arc<Fallback>> {
    socket.set_nonblocking(true)?;
    keep_socket.set_nonblocking(true)?;
    let inner = TokioRuntime.wrap_udp_socket(socket)?;
    let kept = TokioRuntime.wrap_udp_socket(keep_socket)?;
    let fallback = Arc::new(Fallback {
        active: AtomicBool::new(true),
        socket: Mutex::new(Some((kept, keep_packets))),
    });
    endpoint.rebind_abstract(Arc::new(Socket {
        inner,
        packets,
        fallback: Some(fallback.clone()),
    }))?;
    Ok(fallback)
}

fn filter(packets: &dyn Packets, bytes: &mut [u8], meta: &mut RecvMeta) {
    let mut kept = 0;
    for start in (0..meta.len).step_by(meta.stride.max(1)) {
        let end = (start + meta.stride).min(meta.len);
        let part = &mut bytes[start..end];
        let kind = match packets.punched(meta.addr) {
            Some((proven, awaited)) => sort::punched(part, proven, awaited),
            None => sort::listening(part),
        };
        match kind {
            Some(Packet::Quic) => {
                if kept != start {
                    bytes.copy_within(start..end, kept);
                }
                kept += end - start;
            }
            Some(kind) => packets.receive(meta.addr, kind, part),
            None => {}
        }
    }
    meta.len = kept;
}

impl AsyncUdpSocket for Socket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.inner.clone().create_io_poller()
    }
    fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
        self.packets.try_send(self.inner.as_ref(), transmit)
    }
    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }
    fn may_fragment(&self) -> bool {
        self.inner.may_fragment()
    }
    fn max_transmit_segments(&self) -> usize {
        self.inner.max_transmit_segments()
    }
    fn max_receive_segments(&self) -> usize {
        self.inner.max_receive_segments()
    }
    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        match self.inner.poll_recv(cx, bufs, meta) {
            Poll::Ready(Ok(n)) => {
                for (buf, slot) in bufs.iter_mut().zip(meta).take(n) {
                    filter(self.packets.as_ref(), buf, slot);
                }
                Poll::Ready(Ok(n))
            }
            Poll::Ready(Err(error)) => Poll::Ready(Err(error)),
            Poll::Pending => {
                let Some(fallback) = &self.fallback else {
                    return Poll::Pending;
                };
                if !fallback.active.load(Ordering::Acquire) {
                    return Poll::Pending;
                }
                let kept = fallback.socket.lock().unwrap().clone();
                let Some((old, old_packets)) = kept else {
                    return Poll::Pending;
                };
                match old.poll_recv(cx, bufs, meta) {
                    Poll::Ready(Ok(n)) => {
                        for (buf, slot) in bufs.iter_mut().zip(meta).take(n) {
                            filter(old_packets.as_ref(), buf, slot);
                        }
                        Poll::Ready(Ok(n))
                    }
                    Poll::Ready(Err(_)) | Poll::Pending => Poll::Pending,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Debug)]
    struct Path(bool);
    impl Packets for Path {
        fn punched(&self, _: SocketAddr) -> Option<(bool, bool)> {
            Some((self.0, false))
        }
        fn receive(&self, _: SocketAddr, kind: Packet, _: &mut [u8]) {
            assert!(self.0 && kind == Packet::Ours)
        }
    }
    #[test]
    fn split_batch_before_checking_proof_and_quic_bit() {
        for proven in [false, true] {
            let mut data = [[0xa8; 64], [0x40; 64], [0x20; 64], [0x41; 64]].concat();
            let mut meta = RecvMeta {
                stride: 64,
                len: data.len(),
                ..Default::default()
            };
            filter(&Path(proven), &mut data, &mut meta);
            if proven {
                assert_eq!(&data[..meta.len], [[0x40; 64], [0x41; 64]].concat());
            } else {
                assert_eq!(meta.len, 0)
            }
        }
    }
}
