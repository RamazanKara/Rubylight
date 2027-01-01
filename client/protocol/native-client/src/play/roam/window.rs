//! Play and its optional file connection share one migration signal.
//! Quinn owns RTT and MTU discovery. Never let a pre-move ACK restore the
//! old congestion window, or start a new upload before both checks finish.
use nightjar_engine::session::now_us;
use quinn_proto::{
    RttEstimator, TransportConfig,
    congestion::{Controller, ControllerFactory, Cubic, CubicConfig},
};
use rubylight_native::{file::pace::Delivery, quinn::Endpoint, wire::stream::close};
use std::{
    any::Any,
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
}

/// One Play path, optionally shared with a separate file endpoint.
#[derive(Default)]
pub struct Route {
    files: Mutex<Files>,
    generation: AtomicU64,
    pub(in crate::play) silent: AtomicBool,
    pub(crate) checking: tokio::sync::watch::Sender<bool>,
    pub(in crate::play) last_ack: AtomicU64,
}

impl Route {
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
        files.endpoint = Arc::downgrade(endpoint);
        true
    }

    pub(crate) fn transport(self: &Arc<Self>, file: bool) -> Arc<TransportConfig> {
        let mut transport = rubylight_native::client_transport();
        if !file {
            // Small requests never need a larger MTU. Leave discovery on
            // for the separate upload connection.
            transport
                .mtu_discovery_config(None)
                .keep_alive_interval(Some(Duration::from_millis(400)));
        }
        transport.congestion_controller_factory(Arc::new(Factory(self.clone(), file)));
        Arc::new(transport)
    }
    pub(in crate::play) fn start(&self, silent: bool) {
        self.silent.store(silent, Ordering::Release);
        self.checking.send_replace(true);
        self.generation.fetch_add(1, Ordering::AcqRel);
    }
    pub(in crate::play) fn finish(&self) {
        self.silent.store(false, Ordering::Release);
        self.checking.send_replace(false);
    }
}

struct Factory(Arc<Route>, bool);
impl ControllerFactory for Factory {
    fn build(self: Arc<Self>, now: Instant, mtu: u16) -> Box<dyn Controller> {
        Box::new(Path {
            route: self.0.clone(),
            file: self.1,
            delivery: Default::default(),
            since: now,
            generation: self.0.generation.load(Ordering::Acquire),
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
        let next = self.route.generation.load(Ordering::Acquire);
        if next != self.generation {
            self.generation = next;
            self.delivery.reset();
            self.since = now;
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
                self.delivery.ack(bytes, rtt.get());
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
            self.cubic.on_congestion_event(now, sent, persistent, lost);
        }
    }
    fn on_mtu_update(&mut self, mtu: u16) {
        self.cubic.on_mtu_update(mtu);
    }
    fn window(&self) -> u64 {
        if self.file && *self.route.checking.borrow() {
            // Smaller than one packet. The pacer divides by this value.
            1
        } else if self.generation != self.route.generation.load(Ordering::Acquire) {
            self.initial_window()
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
    let route = Route::default();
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
    route.set_punched(true);
    assert!(route.files.lock().unwrap().endpoint.upgrade().is_none());
    let next = new();
    assert!(!route.files(&next));
    assert!(route.files.lock().unwrap().endpoint.upgrade().is_none());
    route.set_punched(false);
    assert!(route.files(&next));
    assert!(Arc::ptr_eq(
        &route.files.lock().unwrap().endpoint.upgrade().unwrap(),
        &next
    ));
}
