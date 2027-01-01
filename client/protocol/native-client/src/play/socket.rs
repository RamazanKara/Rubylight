//! Two receive buffers, one pair of keys and one send lock. Quinn owns the
//! control socket. Its hook only checks the source and posts into a bounded ring.

use super::*;
use crate::media::Receiver;
use nightjar_engine::{
    http::crypto,
    priority::Qos,
    session::{ReceiveBuffer, net, now_us},
    stream_settings::StreamLocation,
};
use rubylight_native::{
    Packets,
    quinn::{AsyncUdpSocket, udp::Transmit},
    wire::{
        datagram::{
            self, Class, FIRST_DATAGRAM, HEADER_BYTES, Part, PartHead, Path, Step, TAG_BYTES, kind,
        },
        sort::Packet,
    },
};
use rubylight_wire::{
    aead_media::{MediaSuite, StreamRole},
    native_budget::{Budget, Class as Traffic},
    native_media::{self, Handshake, Sealer, Zeroizing},
};
use std::sync::mpsc;

pub(super) struct Datagram {
    pub at: u64,
    pub size: usize,
    pub bytes: [u8; FIRST_DATAGRAM],
}

struct Rest {
    host: SocketAddr,
    ring: mpsc::SyncSender<Datagram>,
    send: Arc<Mutex<Budget>>,
}

impl std::fmt::Debug for Rest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Play")
    }
}

impl Packets for Rest {
    fn receive(&self, from: SocketAddr, packet: Packet, bytes: &[u8]) {
        if from != self.host
            || packet != Packet::Ours
            || !(datagram::MIN_DATAGRAM..=FIRST_DATAGRAM).contains(&bytes.len())
        {
            return;
        }
        let mut d = Datagram {
            at: now_us(),
            size: bytes.len(),
            bytes: [0; FIRST_DATAGRAM],
        };
        d.bytes[..bytes.len()].copy_from_slice(bytes);
        let _ = self.ring.try_send(d);
    }

    fn try_send(&self, socket: &dyn AsyncUdpSocket, tx: &Transmit<'_>) -> io::Result<()> {
        let mut order = self.send.lock().unwrap();
        socket.try_send(tx)?;
        order.quic_sent(now_us(), Traffic::Urgent, tx.contents.len() as u32);
        Ok(())
    }
}

pub(super) struct Sockets {
    pub inputs: super::input::Records,
    pub voice: Mutex<super::microphone::Voice>,
    pub motors: Mutex<super::motors::Motors>,
    pub pictures: UdpSocket,
    pub buffer: Option<ReceiveBuffer>,
    pub rest: Mutex<mpsc::Receiver<Datagram>>,
    pub picture_wake: net::NextSocket,
    sound_wake: mpsc::SyncSender<Datagram>,
    pub receive: Mutex<Receiver>,
    socket: UdpSocket,
    order: Arc<Mutex<Budget>>,
    seal: Sealer,
    host: SocketAddr,
}

impl Sockets {
    pub fn send(&self, packet: &mut [u8], class: Traffic, track: u16) -> io::Result<()> {
        let mut order = self.order.lock().unwrap();
        order
            .media(now_us(), track, 0, class, packet.len() as u32, || {
                self.seal.seal(packet).map(|p| p.0)
            })
            .map_err(|_| io::ErrorKind::NotConnected)?;
        self.socket.send_to(packet, self.host)?;
        Ok(())
    }

    pub(super) fn clock_probe(&self, now: u64, stamp: Option<u64>) -> io::Result<()> {
        let question = {
            let mut receiver = self.receive.lock().unwrap();
            match stamp {
                Some(app) => receiver
                    .clock
                    .probe(now, app)
                    .ok_or(io::ErrorKind::WouldBlock)?,
                None => match receiver.clock.ask(now) {
                    Some(c) => c,
                    None => return Ok(()),
                },
            }
        };
        let head = PartHead {
            kind: kind::CLOCK,
            ..Default::default()
        }
        .encode();
        let body = question.encode();
        let mut packet = [0; HEADER_BYTES + datagram::PART_HEAD_BYTES + 24 + TAG_BYTES];
        let (header, bytes) = packet[HEADER_BYTES..].split_at_mut(head.len());
        header.copy_from_slice(&head);
        bytes[..body.len()].copy_from_slice(&body);
        self.send(&mut packet, Traffic::Feedback, 0)
    }

    /// Only after publishing shutdown or replacing this attachment.
    /// A full sound ring already has work to wake its reader. The empty
    /// marker is local, so no peer can send one or receive one.
    pub(super) fn wake_readers(&self) {
        self.picture_wake.wake_for_stop();
        let _ = self.sound_wake.try_send(Datagram {
            at: 0,
            size: 0,
            bytes: [0; FIRST_DATAGRAM],
        });
    }

    pub fn stop(&self) {
        self.inputs.closed.store(true, Ordering::Release);
        self.seal.stop();
        self.receive.lock().unwrap().stop();
    }
}

pub(super) struct Open {
    pub endpoint: Endpoint,
    pub connection: Connection,
    pub urgent: Stream,
    pub hello: HostHello,
    pub sockets: Arc<Sockets>,
    pub kib: [u32; 2],
}

pub(super) async fn open(
    peer: &Peer,
    addr: SocketAddr,
    config: rubylight_native::quinn::ClientConfig,
    offer: ClientHello,
) -> io::Result<Open> {
    let local = net::local_address_toward(addr)?;
    let location = if net::is_private(addr.ip()) || addr.ip().is_loopback() {
        StreamLocation::Local
    } else {
        StreamLocation::Remote
    };
    let bind = |bytes, qos| net::bind_udp_sized(local, bytes, qos, location, true, |_| {});
    let (socket, audio) = bind(256 << 10, Qos::Audio)?;
    // At most 128 datagrams (150 KiB) and 50 ms, enforced again by the consumer.
    let (ring, rest) = mpsc::sync_channel(128);
    let order = Arc::new(Mutex::new(Budget::new(2048)));
    let hook = Rest {
        host: addr,
        ring: ring.clone(),
        send: order.clone(),
    };
    let endpoint = endpoint(socket.try_clone()?, None, Arc::new(hook))?;
    let name = transport::tls_server_name(&peer.host, addr)
        .to_str()
        .into_owned();
    let pending = endpoint
        .connect_with(config, addr, &name)
        .map_err(io::Error::other)?;
    let connection = Connection::new(pending.await?)?;
    let microphone_only = offer.role == role::MICROPHONE;
    let (urgent, hello) = greet(&connection, offer).await?;
    if hello.cipher == 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let suite = MediaSuite::from_cipher_mask_bit(hello.cipher).ok_or(io::ErrorKind::InvalidData)?;
    let context = Handshake {
        alpn: wire::ALPN,
        client_leaf: &peer.device,
        host_leaf: &connection.peer_certificate()?,
        resumed: false,
        admitted: true,
        suite,
        nonce: &hello.nonce,
    }
    .exporter_context()
    .ok_or(io::ErrorKind::InvalidData)?;
    let mut exported = Zeroizing::new([0; 32]);
    connection.export_media(&context, &mut exported)?;
    let (seal, opener) = native_media::connection(exported, suite, StreamRole::Client, addr);
    let mut receive = Receiver::new(opener);
    let picture_wake = net::NextSocket::default();
    let (pictures, buffer) = if microphone_only {
        (socket.try_clone()?, None)
    } else {
        let (pictures, buffer) = bind(4 << 20, Qos::Video)?;
        pictures.connect(addr)?;
        pictures.set_nonblocking(true)?;
        let udp = tokio::net::UdpSocket::from_std(pictures)?;
        tokio::select! {
            biased;
            error = connection.closed() => return Err(error.into()),
            checked = check_path(&udp, &seal, &mut receive) => checked?,
        }
        let pictures = udp.into_std()?;
        picture_wake.prepare(&pictures)?;
        (pictures, buffer)
    };
    let kib = [buffer, audio].map(|b| b.map_or(0, |b| b.granted_kib()));
    let sockets = Arc::new(Sockets {
        voice: Default::default(),
        motors: Default::default(),
        inputs: super::input::Records::new(&connection, hello.kinds.contains(&kind::INPUT)),
        pictures,
        buffer,
        rest: Mutex::new(rest),
        picture_wake,
        sound_wake: ring,
        receive: Mutex::new(receive),
        socket,
        order,
        seal,
        host: addr,
    });
    Ok(Open {
        endpoint,
        connection,
        urgent,
        hello,
        sockets,
        kib,
    })
}

// The picture address is proved from the socket itself, never named in a request.
// Every retry gets a fresh sequence. The caller bounds this by the connection deadline.
async fn check_path(
    udp: &tokio::net::UdpSocket,
    seal: &Sealer,
    receive: &mut Receiver,
) -> io::Result<()> {
    let mut path = Path {
        step: Step::Probe,
        class: Class::Pictures,
        token: crypto::random(),
    };
    let mut packet = [0; FIRST_DATAGRAM];
    loop {
        let head = PartHead {
            kind: kind::PATH,
            ..Default::default()
        }
        .encode();
        let body = HEADER_BYTES + head.len();
        packet[HEADER_BYTES..body].copy_from_slice(&head);
        packet[body..body + datagram::PATH_BYTES].copy_from_slice(&path.encode());
        let size = body + datagram::PATH_BYTES + TAG_BYTES;
        seal.seal(&mut packet[..size])
            .map_err(|_| io::ErrorKind::NotConnected)?;
        udp.send(&packet[..size]).await?;
        let retry = tokio::time::Instant::now() + Duration::from_millis(150);
        while let Ok(got) = tokio::time::timeout_at(retry, udp.recv(&mut packet)).await {
            let Some((_, Part::Path(reply))) = receive.open(&mut packet[..got?], now_us()) else {
                continue;
            };
            if reply.class != Class::Pictures {
                continue;
            }
            match reply.step {
                Step::Challenge => {
                    path.step = Step::Confirm;
                    path.token = reply.token;
                    break;
                }
                Step::Moved if path.step == Step::Confirm && reply.token == path.token => {
                    return Ok(());
                }
                _ => {}
            }
        }
    }
}
