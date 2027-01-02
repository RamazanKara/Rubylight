//! Two receive buffers and one shared sealer. Quinn owns the
//! control socket. Its hook only checks the source and posts into a bounded ring.

mod migration;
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
    wire::{
        datagram::{
            self, Class, FIRST_DATAGRAM, HEADER_BYTES, Part, PartHead, Path, Step, TAG_BYTES, kind,
        },
        sort::Packet,
    },
};
use rubylight_wire::{
    aead_media::{MediaSuite, StreamRole},
    native_media::{self, Handshake, Sealer, Zeroizing},
};
use std::sync::{atomic::AtomicBool, mpsc};

pub(super) struct Datagram {
    pub at: u64,
    pub size: usize,
    pub bytes: [u8; FIRST_DATAGRAM],
}

struct Rest {
    host: SocketAddr,
    checking: Option<tokio::sync::mpsc::Sender<Datagram>>,
    ring: mpsc::SyncSender<Datagram>,
}

impl std::fmt::Debug for Rest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Play")
    }
}

impl Packets for Rest {
    fn receive(&self, from: SocketAddr, packet: Packet, bytes: &mut [u8]) {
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
        if let Some(checking) = &self.checking
            && !checking.is_closed()
        {
            if d.size == migration::SIZE {
                let _ = checking.try_send(d);
            }
            return;
        }
        let _ = self.ring.try_send(d);
    }
}

/// Quinn's `CidQueue::LEN` is 5 (1 active + 4 spare server-issued CIDs).
const SPARE_CIDS: u64 = 4;

pub(super) struct CidBudget {
    seen: u64,
    spares: u64,
}

impl Default for CidBudget {
    fn default() -> Self {
        Self {
            seen: SPARE_CIDS,
            spares: SPARE_CIDS,
        }
    }
}

impl CidBudget {
    fn new(received: u64) -> Self {
        Self {
            seen: received,
            spares: received.min(SPARE_CIDS),
        }
    }

    fn sync(&mut self, connection: Option<&Connection>) {
        if let Some(connection) = connection {
            let received = connection.new_connection_ids();
            let added = received.saturating_sub(self.seen);
            self.seen = self.seen.max(received);
            self.spares = (self.spares + added).min(SPARE_CIDS);
        }
    }

    pub(super) fn available(&mut self, connection: Option<&Connection>) -> u64 {
        self.sync(connection);
        self.spares
    }

    pub(super) fn take(&mut self, connection: Option<&Connection>, min_required: u64) -> bool {
        self.sync(connection);
        if self.spares < min_required.max(1) {
            return false;
        }
        self.spares -= 1;
        true
    }
}

pub(super) struct Sockets {
    pub inputs: Option<super::input::Records>,
    pub voice: Mutex<super::microphone::Voice>,
    pub motors: Mutex<super::motors::Motors>,
    pub pictures: Mutex<Option<UdpSocket>>,
    pub files: Arc<crate::file::Pictures>,
    pub route: Arc<super::roam::Route>,
    location: StreamLocation,
    split: bool,
    pub buffer: Option<ReceiveBuffer>,
    pub rest: Mutex<mpsc::Receiver<Datagram>>,
    pub picture_wake: net::NextSocket,
    sound_wake: mpsc::SyncSender<Datagram>,
    pub receive: Mutex<Receiver>,
    seal: Mutex<(Sealer, UdpSocket)>,
    fallback: Mutex<Option<Arc<rubylight_native::Fallback>>>,
    on_old: AtomicBool,
    cids: Mutex<CidBudget>,
}

impl Sockets {
    pub fn send(&self, packet: &mut [u8]) -> io::Result<()> {
        // Sealer assigns unique numbers. Hold this guard through send_to so
        // the input, mic, feedback and clock workers also send in that order.
        let seal = self.seal.lock().unwrap();
        // A silent NAT might now put even the old socket on a new path.
        // Leave unacknowledged input in the log and advance the mic clock
        // as for packet loss, without exposing another old id there.
        if self.route.silent.load(Ordering::Acquire) {
            return Ok(());
        }
        let (_, destination) = seal
            .0
            .seal(packet)
            .map_err(|_| io::ErrorKind::NotConnected)?;
        seal.1.send_to(packet, destination)?;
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
        self.send_clock(question)
    }

    pub(super) fn clock_sync_probe(
        &self,
        now: u64,
        client_us: u64,
        sequence: u32,
    ) -> io::Result<()> {
        let question = self
            .receive
            .lock()
            .unwrap()
            .clock
            .clock_sync(now, client_us, sequence)
            .ok_or(io::ErrorKind::WouldBlock)?;
        self.send_clock(question)
    }

    fn send_clock(&self, question: datagram::Clock) -> io::Result<()> {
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
        self.send(&mut packet)
    }

    /// Only after publishing shutdown or replacing this attachment.
    /// A full sound ring already has work to wake its reader. The empty
    /// marker is local, so no peer can send one or receive one.
    pub(super) fn wake_readers(&self) {
        self.picture_wake.wake_for_stop();
        self.wake_sound();
    }
    pub(super) fn wake_sound(&self) {
        let _ = self.sound_wake.try_send(Datagram {
            at: 0,
            size: 0,
            bytes: [0; FIRST_DATAGRAM],
        });
    }

    pub(in crate::play) fn drain_rest(&self) {
        let rest = self.rest.lock().unwrap();
        for mut d in rest.try_iter().take(128) {
            self.receive
                .lock()
                .unwrap()
                .open(&mut d.bytes[..d.size], d.at);
        }
    }

    pub(in crate::play) fn on_old(&self) -> bool {
        self.on_old.load(Ordering::Acquire)
    }

    pub(in crate::play) fn spare_cids(&self, connection: Option<&Connection>) -> u64 {
        self.cids.lock().unwrap().available(connection)
    }

    #[cfg(test)]
    pub(in crate::play) fn set_spare_cids_for_test(
        &self,
        connection: Option<&Connection>,
        spares: u64,
    ) {
        let mut cids = self.cids.lock().unwrap();
        cids.sync(connection);
        cids.spares = spares;
    }

    pub fn stop(&self) {
        self.route.finish();
        if let Some(inputs) = &self.inputs {
            inputs.closed.store(true, Ordering::Release);
        }
        if let Some(fallback) = self.fallback.lock().unwrap().take() {
            fallback.stop();
        }
        self.seal.lock().unwrap().0.stop();
        self.receive.lock().unwrap().stop();
    }

    #[cfg(test)]
    pub(in crate::play) fn for_test(udp: UdpSocket, remote: SocketAddr) -> Arc<Self> {
        let (sealer, opener) = native_media::connection(
            Zeroizing::new([9; 32]),
            MediaSuite::Aes128Gcm,
            StreamRole::Client,
            remote,
        );
        let (tx, rx) = mpsc::sync_channel(8);
        Arc::new(Self {
            inputs: None,
            voice: Default::default(),
            motors: Default::default(),
            pictures: Mutex::new(None),
            files: Arc::new(crate::file::Pictures::new(None, 0).unwrap()),
            route: Arc::new(super::roam::Route::default()),
            location: StreamLocation::Local,
            split: false,
            buffer: None,
            rest: Mutex::new(rx),
            picture_wake: net::NextSocket::default(),
            sound_wake: tx,
            receive: Mutex::new(Receiver::new(opener)),
            seal: Mutex::new((sealer, udp)),
            fallback: Mutex::new(None),
            on_old: AtomicBool::new(true),
            cids: Mutex::new(CidBudget::default()),
        })
    }
}

pub(super) struct Open {
    pub endpoint: Endpoint,
    pub config: rubylight_native::quinn::ClientConfig,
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
    // The send side holds the shared sealer through send_to. Do not rely on
    // Quinn making this handle nonblocking when it registers its duplicate.
    socket.set_nonblocking(true)?;
    // At most 128 datagrams (150 KiB) and 50 ms, enforced again by the consumer.
    let (ring, rest) = mpsc::sync_channel(128);
    let hook = Rest {
        host: addr,
        checking: None,
        ring: ring.clone(),
    };
    let endpoint = endpoint(socket.try_clone()?, None, Arc::new(hook))?;
    let name = transport::tls_server_name(&peer.host, addr)
        .to_str()
        .into_owned();
    let route = Arc::new(super::roam::Route::default());
    route.move_files(local, location);
    let mut files = config.clone();
    files.transport_config(route.transport(true));

    let mut config = config;
    config.transport_config(route.transport(false));
    let pending = endpoint
        .connect_with(config, addr, &name)
        .map_err(io::Error::other)?;
    let connection = Connection::new(pending.await?)?;
    let sound_only = matches!(offer.role, role::MICROPHONE | role::SPEAKERS);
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
    if receive.collision {
        connection.close(close::AGAIN);
        return Err(io::ErrorKind::ConnectionAborted.into());
    }
    let picture_wake = net::NextSocket::default();
    let (pictures, buffer) = if sound_only {
        (None, None)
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
        (Some(pictures), buffer)
    };
    let kib = [buffer, audio].map(|b| b.map_or(0, |b| b.granted_kib()));
    let sockets = Arc::new(Sockets {
        files: Arc::new(crate::file::Pictures::new(pictures.as_ref(), kib[0])?),
        voice: Default::default(),
        motors: Default::default(),
        inputs: (!sound_only && hello.kinds.contains(&kind::INPUT))
            .then(|| super::input::Records::new(&connection)),
        pictures: Mutex::new(pictures),
        location,
        route,
        split: !sound_only,
        buffer,
        rest: Mutex::new(rest),
        picture_wake,
        sound_wake: ring,
        receive: Mutex::new(receive),
        seal: Mutex::new((seal, socket)),
        fallback: Mutex::new(None),
        on_old: AtomicBool::new(true),
        cids: Mutex::new(CidBudget::new(connection.new_connection_ids())),
    });
    Ok(Open {
        config: files,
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
    let id = seal
        .candidate(udp.peer_addr()?)
        .map_err(|_| io::ErrorKind::NotConnected)?;
    loop {
        let mut bytes = migration::packet(path);
        seal.claim_for(&id, 1)
            .and_then(|mut batch| batch.seal(&mut bytes))
            .map_err(|_| io::ErrorKind::NotConnected)?;
        udp.send(&bytes).await?;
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
                    return seal
                        .commit_pictures(&id)
                        .map_err(|_| io::ErrorKind::NotConnected.into());
                }
                _ => {}
            }
        }
    }
}
