//! Play datagrams on the endpoint socket, scoped to a paired connection.
mod feedback;
mod session;
pub(crate) use session::{Active, Book, Recovery};
mod packet;
mod send;
pub(crate) mod window;

#[cfg(test)]
mod tests;

use crate::device::Device;
use anyhow::{Context, Result, ensure};
use rubylight_native::{
    Connection, Packets,
    quinn::{AsyncUdpSocket, udp::Transmit},
    wire::{
        ALPN,
        datagram::{self as dg, Header, Part, PartHead, Side, kind},
        hello::{ClientHello, HostHello, role},
        sort::Packet,
    },
};
use rubylight_wire::{
    aead_media::StreamRole,
    native_budget::Class,
    native_media::{self, ConnectionId, Handshake, Opener, Zeroizing},
};
use std::{
    collections::HashMap,
    fmt, io,
    net::{SocketAddr, UdpSocket},
    sync::{Arc, Mutex, RwLock, Weak},
};

#[derive(Default)]
struct Routes {
    ids: HashMap<ConnectionId, Weak<Link>>,
    peers: HashMap<SocketAddr, Weak<Link>>,
}

pub(crate) struct Hub {
    socket: Arc<send::Socket>,
    routes: RwLock<Routes>,
    other: Arc<dyn Packets>,
}

impl fmt::Debug for Hub {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Play socket")
    }
}

impl Hub {
    pub fn new(socket: &UdpSocket, other: Arc<dyn Packets>) -> io::Result<Arc<Self>> {
        Ok(Arc::new(Self {
            socket: send::Socket::new(socket.try_clone()?)?,
            routes: RwLock::default(),
            other,
        }))
    }

    /// The listener and its uplink are shared by all players. Take the
    /// tightest signal without acquiring any player lock under the table.
    pub(crate) fn pressure(&self) -> rubylight_native::file::pace::Pressure {
        self.routes
            .read()
            .unwrap()
            .peers
            .values()
            .filter_map(Weak::upgrade)
            .map(|link| link.output.pressure())
            .max()
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub fn player(&self, certificate: &[u8]) -> Option<Arc<Link>> {
        self.routes
            .read()
            .unwrap()
            .peers
            .values()
            .filter_map(Weak::upgrade)
            .find(|l| l.certificate == certificate && l.current().is_some())
    }

    pub fn admit(
        self: &Arc<Self>,
        device: &Device,
        hello: ClientHello,
        reply: &mut HostHello,
        events: tokio::sync::mpsc::Sender<crate::device::Event>,
    ) -> Result<Option<Guard>> {
        use butterpollo_stream::device_access::VIEW;
        if reply.permissions & VIEW == 0
            || (hello.kinds.is_empty() && hello.role != role::MICROPHONE)
        {
            return Ok(None);
        }
        let suite =
            native_media::choose(hello.ciphers, hello.fastest).context("no media cipher")?;
        let leaf = device.connection.peer_certificate()?;
        let context = Handshake {
            alpn: ALPN,
            client_leaf: leaf.as_ref(),
            host_leaf: &device.service.h.identity.der,
            admitted: device.authorized(),
            resumed: false,
            suite,
            nonce: &reply.nonce,
        }
        .exporter_context()
        .context("media not authorized")?;
        let mut secret = Zeroizing::new([0; 32]);
        device.connection.export_media(&context, &mut secret)?;
        let peer = device.connection.remote_address();
        let (sealer, opener) = native_media::connection(secret, suite, StreamRole::Host, peer);
        let ids = opener.ids().collect::<Vec<_>>();
        let (work, mut packets) = PacketQueue::channel();
        let link = Arc::new(Link {
            work,
            window: window::Window::of(&device.connection).context("missing Play controller")?,
            connection: device.connection.clone(),
            host: Arc::downgrade(&device.service),
            certificate: leaf.as_ref().to_vec(),
            device: device.current(|c| c.uuid.clone()).context("lost pairing")?,
            hello,
            events,
            active: Default::default(),
            closed: Default::default(),
            output: send::Output::new(self.socket.clone(), peer, sealer),
            voice_track: Default::default(),
            inbox: Default::default(),
            desktop: Default::default(),
            opener: Mutex::new(opener),
            ids_changed: Default::default(),
            previous_peer: RwLock::new(None),
            roam_tx: tokio::sync::watch::channel(0).0,
        });
        link.output.bind(&link);
        let mut routes = self.routes.write().unwrap();
        ensure!(
            !routes.peers.contains_key(&peer)
                && ids.iter().all(|id| !routes.ids.contains_key(id))
                && distinct(&ids)
        );
        for id in ids {
            routes.ids.insert(id, Arc::downgrade(&link));
        }
        routes.peers.insert(peer, Arc::downgrade(&link));
        drop(routes);
        // Path, clock and resend work can contend with a worker sealing a
        // batch. Keep it off Quinn's endpoint driver, in arrival order.
        let owner = Arc::downgrade(&link);
        let stop = device.service.stopping.subscribe();
        tokio::task::spawn_blocking(move || {
            // The guard wakes us on disconnect. Keep the listener's drain
            // open until this worker releases its last packet.
            let _stop = stop;
            let mut clock_at = None;
            while let Some(mut packet) = PacketQueue::take(&mut packets) {
                let Some(link) = owner.upgrade() else { break };
                if link.closed.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                // Keep route-table writes and all calls into Quinn off
                // the socket hook. Refresh even if the ring overwrote
                // the packet that introduced the new id.
                if link
                    .ids_changed
                    .swap(false, std::sync::atomic::Ordering::AcqRel)
                {
                    if !link.may_send() {
                        continue;
                    }
                    let ids = link.opener.lock().unwrap().ids().collect();
                    if !link.publish(Some(ids)) {
                        link.connection
                            .close(rubylight_native::wire::stream::close::AGAIN);
                        break;
                    }
                }
                let data = &mut packet.bytes[..packet.len];
                match packet.direction {
                    Direction::Path(from, counter) => link.path(from, counter, packet.at, data),
                    Direction::Receive(from) => link.control(from, packet.at, data, &mut clock_at),
                    Direction::Send(class) => {
                        let _ = link.output.send(class, 0, 0, data);
                    }
                }
            }
        });
        reply.cipher = suite.cipher_mask_bit();
        reply.kinds = vec![kind::FEEDBACK, kind::CLOCK, kind::PATH];
        if link.hello.role == role::PLAY {
            reply.kinds.push(kind::INPUT);
        }
        if device
            .service
            .pipeline
            .as_ref()
            .is_some_and(|p| p.mic.is_some())
            && link.hello.role != role::SPEAKERS
        {
            // HELLO describes the transport. LAUNCH/RESUME and playout
            // check the effective device and application overrides.
            reply.kinds.push(kind::MICROPHONE);
        }
        Ok(Some(Guard {
            link,
            hub: self.clone(),
        }))
    }
}

impl Packets for Hub {
    fn punched(&self, from: SocketAddr) -> Option<(bool, bool)> {
        self.other.punched(from)
    }
    fn receive(&self, from: SocketAddr, kind: Packet, bytes: &mut [u8]) {
        if kind != Packet::Ours {
            return self.other.receive(from, kind, bytes);
        }
        let Some(header) = Header::decode(bytes) else {
            return;
        };
        let Some(link) = self
            .routes
            .read()
            .unwrap()
            .ids
            .get(&header.connection)
            .and_then(Weak::upgrade)
        else {
            return;
        };
        // Before proof, the only possible traffic is one fixed-size
        // path message. Keep other sources out of the media queue.
        let peer = link.output.peer();
        if bytes.len() > dg::FIRST_DATAGRAM
            || bytes.len() != dg::MIN_DATAGRAM + dg::PATH_BYTES && from != peer
        {
            return;
        }
        link.receive(from, peer, link.output.now(), bytes);
    }

    fn try_send(&self, socket: &dyn AsyncUdpSocket, tx: &Transmit<'_>) -> io::Result<()> {
        let link = self
            .routes
            .read()
            .unwrap()
            .peers
            .get(&tx.destination)
            .and_then(Weak::upgrade);
        match link {
            Some(link) => link.output.quic(socket, tx),
            None => self.other.try_send(socket, tx),
        }
    }
}

/// Scoped to the serving task. A detached operation holding a Link cannot
/// prolong its right to seal, open, or route a datagram.
pub(crate) struct Guard {
    pub link: Arc<Link>,
    hub: Arc<Hub>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        let link = Arc::downgrade(&self.link);
        {
            let mut routes = self.hub.routes.write().unwrap();
            routes.ids.retain(|_, owner| !Weak::ptr_eq(&link, owner));
            routes.peers.retain(|_, owner| !Weak::ptr_eq(&link, owner));
        }
        self.link.disconnect();
        self.link.work.close();
        self.link.opener.lock().unwrap().stop();
        self.link.output.stop();
    }
}

#[derive(Clone, Copy)]
enum Direction {
    Receive(SocketAddr),
    Path(SocketAddr, u64),
    Send(Class),
}

#[derive(Clone)]
struct Work {
    direction: Direction,
    at: u64,
    len: usize,
    bytes: [u8; dg::FIRST_DATAGRAM],
}

/// One reader, many producers. The ring overwrites the oldest slot only
/// at capacity. A reader taking a packet must not drop a simultaneous
/// one-shot controller report from a producer.
struct PacketQueue(tokio::sync::broadcast::Sender<Option<Work>>);
type Reader = tokio::sync::broadcast::Receiver<Option<Work>>;
const QUEUE_SIZE: usize = 32;

impl PacketQueue {
    fn channel() -> (Self, Reader) {
        let (tx, rx) = tokio::sync::broadcast::channel(QUEUE_SIZE);
        (Self(tx), rx)
    }

    fn push(&self, direction: Direction, at: u64, bytes: &[u8]) -> bool {
        let mut packet = Work {
            direction,
            at,
            len: bytes.len(),
            bytes: [0; dg::FIRST_DATAGRAM],
        };
        packet.bytes[..bytes.len()].copy_from_slice(bytes);
        self.0.send(Some(packet)).is_ok()
    }

    fn take(packets: &mut Reader) -> Option<Work> {
        use tokio::sync::broadcast::error::RecvError;
        loop {
            match packets.blocking_recv() {
                Ok(packet) => return packet,
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return None,
            }
        }
    }

    fn close(&self) {
        let _ = self.0.send(None);
    }
}

pub(crate) struct Link {
    work: PacketQueue,
    window: Arc<window::Window>,
    connection: Connection,
    host: Weak<crate::Service>,
    certificate: Vec<u8>,
    device: String,
    pub hello: ClientHello,
    events: tokio::sync::mpsc::Sender<crate::device::Event>,
    // None before the first launch. A dropped attachment cannot answer paths.
    active: Mutex<Option<Weak<Active>>>,
    closed: std::sync::atomic::AtomicBool,
    output: send::Output,
    voice_track: std::sync::atomic::AtomicU32,
    inbox: session::input::Inbox,
    desktop: session::desktop::Desktop,
    opener: Mutex<Opener>,
    ids_changed: std::sync::atomic::AtomicBool,
    previous_peer: RwLock<Option<(std::net::IpAddr, std::time::Instant)>>,
    roam_tx: tokio::sync::watch::Sender<u64>,
}

fn distinct(ids: &[ConnectionId]) -> bool {
    ids.iter().enumerate().all(|(i, id)| !ids[..i].contains(id))
}

impl Link {
    pub(crate) fn peer(&self) -> SocketAddr {
        butterpollo_stream::network::udp_peer(self.output.peer())
    }

    /// Play bulk children stay bound to the proven Play IP. Right after Play
    /// proves a new path, the immediately previous proven IP stays accepted
    /// briefly while the client rebinds its file socket.
    pub(crate) fn bulk_ip_allowed(&self, observed: std::net::IpAddr) -> bool {
        let observed = observed.to_canonical();
        if observed == self.peer().ip().to_canonical() {
            return true;
        }
        self.previous_peer.read().unwrap().is_some_and(|(old, at)| {
            old == observed && at.elapsed() < std::time::Duration::from_secs(3)
        })
    }

    pub(crate) fn roam_watch(&self) -> tokio::sync::watch::Receiver<u64> {
        self.roam_tx.subscribe()
    }

    // Only the packet worker publishes ids. Guard::drop removes all routes
    // under the same lock, so a late packet cannot resurrect a closed link.
    fn publish(self: &Arc<Self>, ids: Option<Vec<ConnectionId>>) -> bool {
        let Some(service) = self.host.upgrade() else {
            return false;
        };
        let Some(hub) = service.hub.as_ref() else {
            return false;
        };
        let mut routes = hub.routes.write().unwrap();
        let owner = Arc::downgrade(self);
        let ours = |l: &Weak<Link>| l.ptr_eq(&owner);
        if !routes.peers.values().any(ours) {
            return false;
        }
        if let Some(ids) = ids {
            if !distinct(&ids)
                || ids
                    .iter()
                    .any(|id| routes.ids.get(id).is_some_and(|l| !ours(l)))
            {
                return false;
            }
            routes.ids.retain(|_, l| !ours(l));
            routes
                .ids
                .extend(ids.into_iter().map(|id| (id, owner.clone())));
        } else {
            let peer = self.output.peer();
            if routes.peers.get(&peer).is_some_and(|l| !ours(l)) {
                return false;
            }
            routes.peers.retain(|_, l| !ours(l));
            routes.peers.insert(peer, owner);
        }
        true
    }

    /// Called by the shared input pass. Never take the send order or a socket here.
    fn enqueue_control(&self, class: Class, bytes: &[u8]) -> bool {
        matches!(class, Class::Feedback | Class::Haptics)
            && (dg::MIN_DATAGRAM..=dg::FIRST_DATAGRAM).contains(&bytes.len())
            && self
                .work
                .push(Direction::Send(class), self.output.now(), bytes)
    }

    pub(crate) fn received_control(&self) {
        self.window.received(std::time::Instant::now());
    }

    /// Check the live certificate entry without allocating a Client for each
    /// audio packet. An invitation can end between two submissions.
    fn viewer(&self) -> bool {
        let Some(service) = self.host.upgrade() else {
            return false;
        };
        let Ok(paired) = service.h.paired.read() else {
            return false;
        };
        paired
            .client_by_certificate(&self.certificate)
            .is_some_and(|client| {
                client.uuid == self.device
                    && client.perm & butterpollo_stream::device_access::VIEW != 0
                    && !butterpollo_stream::invites::invited_expired(client)
            })
    }
    // Quinn lends us its datagram buffer. Open once, in place. The
    // opener guard ends before any queue, wake or processing of a reply.
    fn receive(
        self: &Arc<Self>,
        from: SocketAddr,
        peer: SocketAddr,
        received_us: u64,
        packet: &mut [u8],
    ) {
        let Ok(opened) = self.opener.lock().unwrap().open(packet) else {
            return;
        };
        let Some((head, _)) = PartHead::decode(opened.part) else {
            return;
        };
        if self.closed.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        if opened.moved {
            self.ids_changed
                .store(true, std::sync::atomic::Ordering::Release);
        }
        if head.kind == kind::PATH {
            if opened.may_answer_path(false) {
                self.work.push(
                    Direction::Path(from, opened.counter),
                    received_us,
                    opened.part,
                );
            }
            return;
        }
        if from != peer {
            return;
        }
        if !matches!(head.kind, kind::INPUT | kind::MICROPHONE) {
            // Feedback decoding may allocate. Path, clock and resend can
            // take a send turn, so only the worker handles those packets.
            self.work
                .push(Direction::Receive(from), received_us, opened.part);
            return;
        }
        let Some((head, part)) = Part::decode(opened.part, Side::Client) else {
            return;
        };
        // Injection and microphone playout recheck live authorization.
        let at = self.arrival(received_us);
        match part {
            Part::Sound(sound) => self.voice(head, sound),
            Part::Input(part) if head.track == 0 => self.enqueue(at, head.epoch, part),
            _ => {}
        }
    }

    fn arrival(&self, received_us: u64) -> std::time::Instant {
        self.heard(received_us);
        let at = self.output.start + std::time::Duration::from_micros(received_us);
        self.window.received(at);
        at
    }

    fn path(self: &Arc<Self>, from: SocketAddr, counter: u64, received_us: u64, bytes: &[u8]) {
        if !self.may_send() {
            return;
        }
        let Some((_, Part::Path(path))) = Part::decode(bytes, Side::Client) else {
            return;
        };
        let old = self.output.peer();
        let migration = self
            .current()
            .is_some()
            .then(|| self.connection.remote_address());
        let _ = self.output.check(from, counter, path, migration);
        if self.output.peer() != old {
            if !self.publish(None) {
                self.connection
                    .close(rubylight_native::wire::stream::close::AGAIN);
                return;
            }
            *self.previous_peer.write().unwrap() = Some((
                butterpollo_stream::network::udp_peer(old)
                    .ip()
                    .to_canonical(),
                std::time::Instant::now(),
            ));
            self.window.received(std::time::Instant::now());
            self.roamed();
            self.heard(received_us);
        }
    }

    fn control(&self, from: SocketAddr, received_us: u64, part: &[u8], clock_at: &mut Option<u64>) {
        if from != self.output.peer() || !self.may_send() {
            return;
        }
        let Some((head, part)) = Part::decode(part, Side::Client) else {
            return;
        };
        self.arrival(received_us);
        match part {
            Part::Clock(mut clock) if head.flags & dg::CLOCK_ANSWER == 0 => {
                if clock_at.is_some_and(|last| {
                    received_us.saturating_sub(last)
                        < 1_000_000 / u64::from(dg::MAX_CLOCKS_PER_SECOND)
                }) {
                    return;
                }
                *clock_at = Some(received_us);
                let mut reply = [0; dg::MIN_DATAGRAM + 24];
                let at = dg::HEADER_BYTES + dg::PART_HEAD_BYTES;
                reply[dg::HEADER_BYTES..at].copy_from_slice(
                    &PartHead {
                        kind: kind::CLOCK,
                        flags: dg::CLOCK_ANSWER,
                        ..Default::default()
                    }
                    .encode(),
                );
                clock.received_us = received_us;
                clock.answered_us = self.output.now();
                reply[at..at + 24].copy_from_slice(&clock.encode());
                let _ = self.output.send(Class::Feedback, 0, 0, &mut reply);
            }
            Part::Feedback(report) => {
                if self.output.feedback(&report, self.connection.rtt())
                    && let Some(active) = self.current()
                {
                    active.feedback(self, &report);
                }
            }
            _ => {}
        }
    }
}
