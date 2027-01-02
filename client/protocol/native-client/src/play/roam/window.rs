//! Play and its optional file connection share one migration signal.
//! Quinn owns RTT and MTU discovery. Never let a pre-move ACK restore the
//! old congestion window, or start a new upload before both checks finish.
use nightjar_engine::{
    priority::Qos,
    session::{net, now_us},
    stream_settings::StreamLocation,
};
use quinn_proto::{
    RttEstimator, TransportConfig,
    congestion::{Controller, ControllerFactory, Cubic, CubicConfig},
};
use rubylight_native::{file::pace::Delivery, quinn::Endpoint, wire::stream::close};
use std::{
    any::Any,
    net::SocketAddr,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Default)]
struct Files {
    punched: bool,
    endpoint: Weak<Endpoint>,
    path: Option<(SocketAddr, StreamLocation)>,
    deliveries: Vec<Weak<Delivery>>,
}

fn rebind_files(
    endpoint: &Endpoint,
    local: SocketAddr,
    location: StreamLocation,
) -> std::io::Result<()> {
    let (socket, _) =
        net::bind_udp_sized(local, 4 << 20, Qos::BestEffort, location, false, |_| {})?;
    rubylight_native::rebind(endpoint, socket, Arc::new(()))
}

/// One Play path, optionally shared with a separate file endpoint.
pub struct Route {
    origin: Instant,
    files: Mutex<Files>,
    generation: AtomicU64,
    file_generation: AtomicU64,
    file_moved_ns: AtomicU64,
    pub(in crate::play) silent: AtomicBool,
    checking_fast: AtomicBool,
    pub(crate) checking: tokio::sync::watch::Sender<bool>,
    pub(in crate::play) last_ack: AtomicU64,
}

impl Default for Route {
    fn default() -> Self {
        Self {
            origin: Instant::now(),
            files: Mutex::default(),
            generation: AtomicU64::new(0),
            file_generation: AtomicU64::new(0),
            file_moved_ns: AtomicU64::new(0),
            silent: AtomicBool::new(false),
            checking_fast: AtomicBool::new(false),
            checking: tokio::sync::watch::Sender::default(),
            last_ack: AtomicU64::new(0),
        }
    }
}

impl Route {
    fn generation(&self, file: bool) -> u64 {
        if file {
            self.file_generation.load(Ordering::Acquire)
        } else {
            self.generation.load(Ordering::Acquire)
        }
    }

    fn file_moved_at(&self) -> Instant {
        self.origin + Duration::from_nanos(self.file_moved_ns.load(Ordering::Acquire))
    }

    fn register_delivery(&self, delivery: &Arc<Delivery>) -> u64 {
        let mut files = self.files.lock().unwrap();
        files.deliveries.retain(|d| d.strong_count() > 0);
        files.deliveries.push(Arc::downgrade(delivery));
        let generation = self.file_generation.load(Ordering::Acquire);
        delivery.reset_to(generation);
        generation
    }
    pub(crate) fn file_delivery(
        connection: &rubylight_native::Connection,
    ) -> Option<Arc<Delivery>> {
        connection
            .congestion_state()
            .into_any()
            .downcast::<Path>()
            .ok()
            .map(|p| p.delivery)
    }
    /// Internet Play sets this when it has proven only the shared port.
    /// Drop the child connection on a transition to a punched path. A
    /// subsequent file attempt must use the existing Play endpoint.
    pub fn set_punched(&self, punched: bool) {
        let separate = {
            let mut files = self.files.lock().unwrap();
            files.punched = punched;
            if !punched {
                return;
            }
            std::mem::take(&mut files.endpoint).upgrade()
        };
        if let Some(endpoint) = separate {
            endpoint.close(close::CANCELLED.into(), &[]);
        }
    }

    /// The file pool owns this ordinary-priority endpoint. False means
    /// the pool must instead use the already punched Play socket.
    pub fn files(&self, endpoint: &Arc<Endpoint>) -> bool {
        let mut files = self.files.lock().unwrap();
        if files.punched {
            return false;
        }
        // The pool may have begun opening its socket just before a
        // change. Never leave a new child behind on the old address.
        let Ok(at) = endpoint.local_addr() else {
            return false;
        };
        if let Some((local, location)) = files.path
            && net::with_port(at, 0) != net::with_port(local, 0)
            && rebind_files(endpoint, local, location).is_err()
        {
            return false;
        }
        let previous = std::mem::replace(&mut files.endpoint, Arc::downgrade(endpoint));
        drop(files);
        if let Some(old) = previous.upgrade()
            && !Arc::ptr_eq(&old, endpoint)
        {
            old.close(close::CANCELLED.into(), &[]);
        }
        true
    }

    /// Called once at startup and on the proven path, before releasing
    /// queued writes. A port-only change also needs a fresh NAT mapping.
    pub(in crate::play) fn move_files(&self, local: SocketAddr, location: StreamLocation) {
        let mut files = self.files.lock().unwrap();
        files.path = Some((local, location));
        let failed = if let Some(child) = files.endpoint.upgrade()
            && rebind_files(&child, local, location).is_err()
        {
            files.endpoint = Weak::new();
            Some(child)
        } else {
            None
        };
        let moved_ns = Instant::now()
            .saturating_duration_since(self.origin)
            .as_nanos() as u64;
        self.file_moved_ns.fetch_max(moved_ns, Ordering::Release);
        let next = self.file_generation.load(Ordering::Relaxed) + 1;
        files.deliveries.retain(|d| {
            if let Some(delivery) = d.upgrade() {
                delivery.reset_to(next);
                true
            } else {
                false
            }
        });
        self.file_generation.store(next, Ordering::Release);
        drop(files);
        if let Some(child) = failed {
            // The caller can retry the transfer. Never undo proven media.
            child.close(close::CANCELLED.into(), &[]);
        }
    }

    pub(crate) fn transport(self: &Arc<Self>, file: bool) -> Arc<TransportConfig> {
        let mut transport = rubylight_native::client_transport();
        // A local rebind preserves Quinn's last discovered MTU. Large
        // packets from the previous network can delay an active upload
        // for multiple loss rounds on the new one. Use the proven minimum
        // on both client paths that may move.
        if !file || self.files.lock().unwrap().path.is_some() {
            transport.mtu_discovery_config(None);
        }
        if !file {
            transport.keep_alive_interval(Some(Duration::from_millis(400)));
        }
        transport.congestion_controller_factory(Arc::new(Factory(self.clone(), file)));
        Arc::new(transport)
    }
    pub(in crate::play) fn start(&self, silent: bool) {
        self.silent.store(silent, Ordering::Release);
        self.checking_fast.store(true, Ordering::Release);
        self.checking.send_replace(true);
        self.generation.fetch_add(1, Ordering::AcqRel);
    }
    pub(in crate::play) fn finish(&self) {
        self.silent.store(false, Ordering::Release);
        self.checking_fast.store(false, Ordering::Release);
        self.checking.send_replace(false);
    }

    #[cfg(test)]
    pub(in crate::play) fn checking_fast(&self) -> bool {
        self.checking_fast.load(Ordering::Acquire)
    }
}

struct Factory(Arc<Route>, bool);
impl ControllerFactory for Factory {
    fn build(self: Arc<Self>, now: Instant, mtu: u16) -> Box<dyn Controller> {
        let delivery = Arc::new(Delivery::default());
        let generation = if self.1 {
            self.0.register_delivery(&delivery)
        } else {
            let generation = self.0.generation(false);
            delivery.reset_to(generation);
            generation
        };
        Box::new(Path {
            route: self.0.clone(),
            file: self.1,
            delivery,
            since: now,
            generation,
            cubic: Cubic::new(Arc::new(CubicConfig::default()), now, mtu),
        })
    }
}

#[derive(Clone)]
struct Path {
    route: Arc<Route>,
    file: bool,
    delivery: Arc<Delivery>,
    since: Instant,
    generation: u64,
    cubic: Cubic,
}
impl Path {
    fn reset_if_moved(&mut self, now: Instant) {
        let next = self.route.generation(self.file);
        if next != self.generation {
            self.generation = next;
            self.delivery.reset_to(next);
            self.since = if self.file {
                now.max(self.route.file_moved_at())
            } else {
                now
            };
            self.cubic = Cubic::new(Arc::new(CubicConfig::default()), now, 1200);
        }
    }
}

impl Controller for Path {
    fn on_sent(&mut self, now: Instant, bytes: u64, number: u64) {
        self.reset_if_moved(now);
        self.cubic.on_sent(now, bytes, number);
    }
    fn on_ack(
        &mut self,
        now: Instant,
        sent: Instant,
        bytes: u64,
        limited: bool,
        rtt: &RttEstimator,
    ) {
        self.reset_if_moved(now);
        if sent >= self.since {
            if self.file {
                if !self.route.checking_fast.load(Ordering::Acquire) {
                    self.delivery
                        .ack(bytes, now.saturating_duration_since(sent), rtt.get());
                }
            } else {
                self.route.last_ack.store(now_us(), Ordering::Release);
            }
            self.cubic.on_ack(now, sent, bytes, limited, rtt);
        }
    }
    fn on_end_acks(&mut self, now: Instant, flight: u64, limited: bool, largest: Option<u64>) {
        self.cubic.on_end_acks(now, flight, limited, largest);
    }
    fn on_congestion_event(&mut self, now: Instant, sent: Instant, persistent: bool, lost: u64) {
        self.reset_if_moved(now);
        if sent >= self.since {
            if self.file && !self.route.checking_fast.load(Ordering::Acquire) {
                self.delivery.lost(lost);
            }
            self.cubic.on_congestion_event(now, sent, persistent, lost);
        }
    }
    fn on_mtu_update(&mut self, mtu: u16) {
        self.cubic.on_mtu_update(mtu);
    }
    fn window(&self) -> u64 {
        if self.file && self.route.checking_fast.load(Ordering::Acquire) {
            // Smaller than one packet. The pacer divides by this value.
            1
        } else if self.generation != self.route.generation(self.file) {
            if self.file {
                self.initial_window().min(4 * 1200)
            } else {
                self.initial_window()
            }
        } else {
            self.delivery.window(self.cubic.window())
        }
    }
    fn initial_window(&self) -> u64 {
        self.cubic.initial_window()
    }
    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(self.clone())
    }
    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

#[tokio::test]
async fn roaming_files_only_register_on_an_unpunched_path() {
    check_file_path(false).await;
}

#[tokio::test]
async fn roaming_files_replaced_socket_must_close_its_connection() {
    check_file_path(true).await;
}

#[cfg(test)]
async fn check_file_path(replace: bool) {
    use nightjar_engine::http::identity::tests::{fixture, fixture_host};
    let route = Arc::new(Route::default());
    let new = || {
        Arc::new(
            rubylight_native::endpoint(
                std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
                None,
                Arc::new(()),
            )
            .unwrap(),
        )
    };
    let first = new();
    assert!(route.files(&first));
    assert_eq!(Arc::strong_count(&first), 1);
    drop(first);
    assert!(route.files.lock().unwrap().endpoint.upgrade().is_none());

    let separate = new();
    assert!(route.files(&separate));
    let before = separate.local_addr().unwrap();
    let other = SocketAddr::from(([127, 0, 0, 2], 0));
    let (server, _pc) = crate::tests::pair();
    let mut config = rubylight_native::client_config(
        crate::identity(&fixture()),
        Some(fixture_host().certificate_der()),
        false,
    )
    .unwrap();
    config.transport_config(route.transport(true));
    tokio::time::timeout(Duration::from_secs(5), async {
        let connecting = separate
            .connect_with(config, server.local_addr().unwrap(), "127.0.0.1")
            .unwrap();
        let (client, host) = tokio::join!(connecting, async {
            server.accept().await.unwrap().await.unwrap()
        });
        let client = client.unwrap();
        let (mut send, _response) = client.open_bi().await.unwrap();
        send.write_all(&[1]).await.unwrap();
        let (_reply, mut recv) = host.accept_bi().await.unwrap();
        let mut byte = [0];
        recv.read_exact(&mut byte).await.unwrap();
        assert_eq!(byte, [1]);
        // Both migrations continue on one QUIC stream, at the same offset.
        for (marker, target) in [(2, before), (3, other)] {
            let previous = separate.local_addr().unwrap();
            route.start(false);
            route.move_files(target, StreamLocation::Local);
            route.finish();
            let local = separate.local_addr().unwrap();
            assert_ne!(previous, local);
            assert_eq!(local.ip(), target.ip());
            send.write_all(&[marker]).await.unwrap();
            recv.read_exact(&mut byte).await.unwrap();
            assert_eq!(byte, [marker]);
            assert_eq!(host.remote_address(), local);
        }
        assert!(route.files(&separate));
        assert!(client.close_reason().is_none());
        if replace {
            let replacement = new();
            assert!(route.files(&replacement));
            assert!(
                matches!(
                    tokio::time::timeout(Duration::from_secs(1), client.closed()).await,
                    Ok(rubylight_native::quinn::ConnectionError::LocallyClosed)
                ),
                "replacing an endpoint must close its existing connection"
            );
        }
        route.set_punched(true);
        assert!(matches!(
            client.closed().await,
            rubylight_native::quinn::ConnectionError::LocallyClosed
        ));
    })
    .await
    .unwrap();
    assert!(route.files.lock().unwrap().endpoint.upgrade().is_none());
    let next = new();
    assert!(!route.files(&next));
    assert_eq!(next.local_addr().unwrap().ip(), before.ip());
    assert!(route.files.lock().unwrap().endpoint.upgrade().is_none());
    route.set_punched(false);
    assert!(route.files(&next));
    assert_eq!(next.local_addr().unwrap().ip(), other.ip());
    assert!(Arc::ptr_eq(
        &route.files.lock().unwrap().endpoint.upgrade().unwrap(),
        &next
    ));
}

#[tokio::test]
async fn review_m7_file_upload_stays_within_1200_mtu_after_rebind() {
    use nightjar_engine::http::identity::tests::{fixture, fixture_host};
    let route = Arc::new(Route::default());
    let separate = Arc::new(
        rubylight_native::endpoint(
            std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
            None,
            Arc::new(()),
        )
        .unwrap(),
    );
    route.move_files(separate.local_addr().unwrap(), StreamLocation::Local);
    assert!(route.files(&separate));
    let (server, _pc) = crate::tests::pair();
    let mut config = rubylight_native::client_config(
        crate::identity(&fixture()),
        Some(fixture_host().certificate_der()),
        false,
    )
    .unwrap();
    config.transport_config(route.transport(true));
    tokio::time::timeout(Duration::from_secs(5), async {
        let connecting = separate
            .connect_with(config, server.local_addr().unwrap(), "127.0.0.1")
            .unwrap();
        let (client, host) = tokio::join!(connecting, async {
            server.accept().await.unwrap().await.unwrap()
        });
        let client = client.unwrap();
        let reader = tokio::spawn(async move {
            let (_reply, mut recv) = host.accept_bi().await.unwrap();
            let mut drain = [0u8; 4096];
            while let Ok(Some(_)) = recv.read(&mut drain).await {}
        });
        let (mut send, _response) = client.open_bi().await.unwrap();
        let chunk = vec![0x5a; 64 << 10];
        send.write_all(&chunk).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;

        route.start(false);
        route.move_files(SocketAddr::from(([127, 0, 0, 1], 0)), StreamLocation::Local);
        route.finish();
        send.write_all(&chunk).await.unwrap();
        let mtu = client.stats().path.current_mtu;
        reader.abort();
        assert!(
            mtu <= 1200,
            "file upload QUIC MTU stayed at {mtu} (> 1200) after rebind"
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn pre_move_ack_before_move_files_never_poisons_file_pacing_base() {
    use nightjar_engine::http::identity::tests::{fixture, fixture_host};
    use rubylight_native::{
        Packets,
        file::pace::{Pressure, Turns},
        quinn::{AsyncUdpSocket, udp::Transmit},
    };
    #[derive(Debug, Default)]
    struct DropOnce(AtomicBool);
    impl Packets for DropOnce {
        fn try_send(
            &self,
            socket: &dyn AsyncUdpSocket,
            transmit: &Transmit<'_>,
        ) -> std::io::Result<()> {
            if self.0.swap(false, Ordering::AcqRel) {
                return Ok(());
            }
            socket.try_send(transmit)
        }
    }
    // Keep all old-path (127.0.0.1) ACKs flowing unhindered, including late
    // pre-move ACKs, while withholding sub-millisecond loopback replies to the
    // new path (127.0.0.2) that this test models as a 60 ms network.
    #[derive(Debug)]
    struct DropNewPath;
    impl Packets for DropNewPath {
        fn try_send(
            &self,
            socket: &dyn AsyncUdpSocket,
            transmit: &Transmit<'_>,
        ) -> std::io::Result<()> {
            if transmit.destination.ip()
                == std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 2))
            {
                return Ok(());
            }
            socket.try_send(transmit)
        }
    }
    let drop_once = Arc::new(DropOnce::default());
    let route = Arc::new(Route::default());
    let separate = Arc::new(
        rubylight_native::endpoint(
            std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
            None,
            drop_once.clone(),
        )
        .unwrap(),
    );
    route.move_files(separate.local_addr().unwrap(), StreamLocation::Local);
    assert!(route.files(&separate));
    let (server, _pc, _server_socket) = crate::tests::pair_with(Arc::new(DropNewPath));
    let mut config = rubylight_native::client_config(
        crate::identity(&fixture()),
        Some(fixture_host().certificate_der()),
        false,
    )
    .unwrap();
    config.transport_config(route.transport(true));
    tokio::time::timeout(Duration::from_secs(10), async {
        let connecting = separate
            .connect_with(config, server.local_addr().unwrap(), "127.0.0.1")
            .unwrap();
        let (client, host) = tokio::join!(connecting, async {
            server.accept().await.unwrap().await.unwrap()
        });
        let client = client.unwrap();
        let wrapped = rubylight_native::Connection::new(client.clone()).unwrap();
        let delivery = Route::file_delivery(&wrapped).expect("file delivery controller");
        let reader = tokio::spawn(async move {
            let (_reply, mut recv) = host.accept_bi().await.unwrap();
            let mut drain = [0u8; 4096];
            while let Ok(Some(_)) = recv.read(&mut drain).await {}
        });
        let (mut send, _response) = client.open_bi().await.unwrap();
        send.write_all(&vec![0x5a; 32 << 10]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;

        // Drop one loopback datagram, then start a route check before
        // move_files() rebinds. Quinn's PTO probe bypasses window() == 1 on
        // the old fast socket and is ACKed in sub-millisecond loopback RTT.
        drop_once.0.store(true, Ordering::Release);
        send.write_all(&[0x5b; 1200]).await.unwrap();
        while drop_once.0.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        route.start(false);
        tokio::time::sleep(Duration::from_millis(120)).await;

        route.move_files(SocketAddr::from(([127, 0, 0, 2], 0)), StreamLocation::Local);
        route.finish();

        // Next ACK comes from the new 60 ms network. If the pre-move fast ACK
        // survived move_files(), base is sub-millisecond and the window collapses
        // to 3 * MTU (3,600 bytes).
        delivery.ack(1200, Duration::from_millis(60), Duration::from_millis(60));
        let turns = Turns::new(delivery.clone(), 4096, || Pressure::Playing, |_| {}).unwrap();
        let _ = turns.take(1200).await.unwrap();
        let cap = delivery.window(1 << 20);
        reader.abort();
        assert!(
            cap >= 30_000,
            "pre-move fast ACK poisoned pacing window to {cap} bytes (expected >= 30_000 for 60 ms path)"
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn deferred_path_reset_never_wipes_post_move_ack_or_first_flight_cap() {
    use rubylight_native::file::pace::{Pressure, Turns};
    let route = Arc::new(Route::default());
    let mut controller = Arc::new(Factory(route.clone(), true)).build(Instant::now(), 1200);
    let delivery = controller
        .clone_box()
        .into_any()
        .downcast::<Path>()
        .unwrap()
        .delivery;
    let turns = Turns::new(delivery.clone(), 4096, || Pressure::Playing, |_| {}).unwrap();

    // Move 1: file pace sets the 4-packet first-flight cap before Quinn's first
    // post-move on_sent(). Path::reset_if_moved must not reset Delivery a second
    // time and uncap Cubic back to its full initial window.
    route.move_files(SocketAddr::from(([127, 0, 0, 2], 0)), StreamLocation::Local);
    let _ = turns.take(1200).await.unwrap();
    assert_eq!(delivery.window(1 << 20), 4 * 1200);
    controller.on_sent(Instant::now(), 1200, 1);
    assert_eq!(
        controller.window(),
        4 * 1200,
        "deferred Path::reset_if_moved uncapped first-flight window"
    );

    // Move 2: a post-move 60 ms ACK arrives before Path::reset_if_moved runs.
    // The deferred controller callback must not wipe delivery.rtt back to 0.
    route.move_files(SocketAddr::from(([127, 0, 0, 1], 0)), StreamLocation::Local);
    delivery.ack(1200, Duration::from_millis(60), Duration::from_millis(60));
    controller.on_sent(Instant::now(), 1200, 2);
    let _ = turns.take(1200).await.unwrap();
    let cap = delivery.window(1 << 20);
    assert!(
        cap >= 30_000,
        "deferred Path::reset_if_moved wiped post-move 60 ms ACK (cap={cap})"
    );
}
