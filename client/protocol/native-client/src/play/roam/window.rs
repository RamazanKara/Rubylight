//! Play and its optional file connection share one migration signal.
//! Quinn owns RTT and MTU discovery. Never let a pre-move ACK restore the
//! old congestion window, or start a new upload before both checks finish.
use nightjar_engine::session::now_us;
use quinn_proto::{
    RttEstimator, TransportConfig,
    congestion::{Controller, ControllerFactory, Cubic, CubicConfig},
};
use std::{
    any::Any,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Default)]
pub(in crate::play) struct Route {
    generation: AtomicU64,
    pub silent: AtomicBool,
    pub checking: tokio::sync::watch::Sender<bool>,
    pub last_ack: AtomicU64,
}

impl Route {
    pub fn transport(self: &Arc<Self>, file: bool) -> Arc<TransportConfig> {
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
    pub fn start(&self, silent: bool) {
        self.silent.store(silent, Ordering::Release);
        self.checking.send_replace(true);
        self.generation.fetch_add(1, Ordering::AcqRel);
    }
    pub fn finish(&self) {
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
    since: Instant,
    generation: u64,
    cubic: Cubic,
}
impl Path {
    fn reset_if_moved(&mut self, now: Instant) {
        let next = self.route.generation.load(Ordering::Acquire);
        if next != self.generation {
            self.generation = next;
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
            if !self.file {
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
            self.cubic.window()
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
