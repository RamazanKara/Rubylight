//! A loopback link. Delay each direction independently without charging a new RTT for
//! each read or packet in a flight. TCP's real three-way handshake is local, so account
//! for its missing line RTT once, before the first TLS bytes reach the server.
use super::LOCAL;
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream},
    net::{TcpStream, UdpSocket},
    sync::mpsc,
    task::JoinHandle,
};

async fn delay(until: Instant) {
    if until > Instant::now() {
        // Use the OS high resolution sleep on Windows, even on a 15.6ms system timer.
        tokio::task::spawn_blocking(move || {
            std::thread::sleep(until.saturating_duration_since(Instant::now()));
        })
        .await
        .unwrap();
    }
}

pub(super) struct Line {
    pub base: u16,
    server: Arc<Mutex<Option<SocketAddr>>>,
    relay: JoinHandle<()>,
    sent: Arc<AtomicUsize>,
}

impl Drop for Line {
    fn drop(&mut self) {
        self.relay.abort();
    }
}

impl Line {
    pub fn new(rtt: Duration) -> Self {
        let (socket, base) = loop {
            let socket = std::net::UdpSocket::bind(LOCAL).unwrap();
            let port = socket.local_addr().unwrap().port();
            if let Some(base) = port.checked_add(5) {
                socket.set_nonblocking(true).unwrap();
                break (UdpSocket::from_std(socket).unwrap(), base);
            }
        };
        let server = Arc::new(Mutex::new(None));
        let sent = Arc::new(AtomicUsize::new(0));
        let relay = tokio::spawn(relay(socket, server.clone(), rtt / 2, sent.clone()));
        Self {
            base,
            server,
            relay,
            sent,
        }
    }

    pub fn forward_to(&self, addr: SocketAddr) {
        assert!(addr.ip().is_loopback());
        *self.server.lock().unwrap() = Some(addr);
    }

    pub fn host_packets(&self) -> usize {
        self.sent.load(Ordering::Acquire)
    }

    pub fn block(&self) {
        *self.server.lock().unwrap() = None;
    }
}

type Datagram = (Instant, Vec<u8>);

async fn transmit(
    socket: &UdpSocket,
    mut queue: mpsc::Receiver<Datagram>,
    destination: SocketAddr,
) {
    while let Some((at, bytes)) = queue.recv().await {
        delay(at).await;
        let _ = socket.send_to(&bytes, destination).await;
    }
}

async fn relay(
    socket: UdpSocket,
    server: Arc<Mutex<Option<SocketAddr>>>,
    latency: Duration,
    sent: Arc<AtomicUsize>,
) {
    // A closing connection can still send ACKs. Never let them redirect the next
    // connection's handshake to a previous client socket.
    let socket = Arc::new(socket);
    let mut buffer = vec![0; 65536];
    let mut flows = HashMap::new();
    let mut running = tokio::task::JoinSet::new();
    while let Ok((len, src)) = socket.recv_from(&mut buffer).await {
        let Some(host) = *server.lock().unwrap() else {
            continue;
        };
        let at = Instant::now() + latency;
        let flow = flows.entry((src, host)).or_insert_with(|| {
            let (send, from_client) = mpsc::channel(256);
            let client = socket.clone();
            let packets = sent.clone();
            let server = server.clone();
            running.spawn(async move {
                let upstream = UdpSocket::bind(LOCAL).await.unwrap();
                let (to_client, from_host) = mpsc::channel(256);
                let receive = async {
                    let mut data = vec![0; 65536];
                    while let Ok((n, source)) = upstream.recv_from(&mut data).await {
                        if source != host || *server.lock().unwrap() != Some(host) {
                            continue;
                        }
                        packets.fetch_add(1, Ordering::Release);
                        to_client
                            .send((Instant::now() + latency, data[..n].to_vec()))
                            .await
                            .unwrap();
                    }
                };
                tokio::select! {
                    _=transmit(&upstream,from_client,host)=>(),
                    _=transmit(&client,from_host,src)=>(),
                    _=receive=>(),
                }
            });
            send
        });
        if flow.send((at, buffer[..len].to_vec())).await.is_err() {
            flows.remove(&(src, host));
        }
    }
}

pub(super) fn tcp(stream: TcpStream, rtt: Duration) -> DuplexStream {
    let (app, link) = tokio::io::duplex(128 * 1024);
    let (incoming, outgoing) = stream.into_split();
    let (response, request) = tokio::io::split(link);
    tokio::spawn(pipe(incoming, request, rtt / 2, rtt));
    tokio::spawn(pipe(response, outgoing, rtt / 2, Duration::ZERO));
    app
}

async fn pipe(
    mut from: impl AsyncRead + Unpin,
    mut to: impl AsyncWrite + Unpin,
    latency: Duration,
    handshake: Duration,
) {
    let (tx, mut rx) = mpsc::channel::<(Instant, Vec<u8>)>(16);
    let read = async move {
        let mut buf = vec![0; 16 * 1024];
        let first = Instant::now() + handshake + latency;
        while let Ok(n) = from.read(&mut buf).await {
            let at = (Instant::now() + latency).max(first);
            if n == 0 || tx.send((at, buf[..n].to_vec())).await.is_err() {
                break;
            }
        }
    };
    let write = async move {
        while let Some((at, data)) = rx.recv().await {
            delay(at).await;
            if to.write_all(&data).await.is_err() {
                break;
            }
        }
        let _ = to.shutdown().await;
    };
    tokio::join!(read, write);
}
