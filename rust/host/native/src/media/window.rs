//! Media and idle paths use Cubic. An active file transfer follows its
//! own delay and delivery window, independent of the picture allowance.
//! A controller is called under Quinn's lock. Only atomics cross that lock.
use quinn_proto::{
    RttEstimator,
    congestion::{Controller, ControllerFactory, Cubic, CubicConfig},
};
use rubylight_native::Connection;
use rubylight_wire::native_budget::{Budget, Class, Flight};
use std::{
    any::Any,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

pub(crate) struct Window {
    origin: Instant,
    received_us: AtomicU64,
    file_since_ns: AtomicU64,
    limit: AtomicU64,
    in_flight: AtomicU64,
    pub files: Arc<rubylight_native::file::pace::Delivery>,
}

impl Window {
    pub fn of(connection: &Connection) -> Option<Arc<Self>> {
        connection
            .congestion_state()
            .into_any()
            .downcast::<Play>()
            .ok()
            .map(|state| state.window)
    }
    /// Drop stale file pacing samples and ignore pre-move ACKs after a route change.
    pub fn reset_files(&self, at: Instant) {
        self.file_since_ns.fetch_max(
            at.saturating_duration_since(self.origin).as_nanos() as u64,
            Ordering::Release,
        );
        self.files.reset();
    }
    fn file_since(&self) -> Instant {
        self.origin + std::time::Duration::from_nanos(self.file_since_ns.load(Ordering::Acquire))
    }
    /// QUIC ACKs and authenticated Play packets share one inactivity clock.
    pub fn received(&self, at: Instant) {
        self.received_us.fetch_max(
            at.saturating_duration_since(self.origin).as_micros() as u64,
            Ordering::Relaxed,
        );
    }
    pub fn last_received(&self) -> Instant {
        self.origin + std::time::Duration::from_micros(self.received_us.load(Ordering::Relaxed))
    }
    pub fn update(&self, budget: &Budget, now: u64) {
        let flight = Flight {
            in_flight: self.in_flight.load(Ordering::Relaxed),
            queued: 0,
        };
        self.limit.store(
            budget.window(now, Class::Urgent, flight).bytes,
            Ordering::Relaxed,
        );
    }
    pub fn clear(&self) {
        self.limit.store(0, Ordering::Relaxed);
    }
}

pub(crate) struct Factory {
    window: Arc<Window>,
}
impl Factory {
    /// One shared window per accepted QUIC connection so Quinn path migrations
    /// (including spoofed 1-RTT packets) cannot detach the Play media budget or
    /// inactivity clock from the active congestion controller.
    pub fn new() -> Self {
        Self {
            window: Arc::new(Window {
                origin: Instant::now(),
                received_us: AtomicU64::new(0),
                file_since_ns: AtomicU64::new(0),
                limit: AtomicU64::new(0),
                in_flight: AtomicU64::new(0),
                files: Arc::new(rubylight_native::file::pace::Delivery::download()),
            }),
        }
    }
}
impl ControllerFactory for Factory {
    fn build(self: Arc<Self>, now: Instant, mtu: u16) -> Box<dyn Controller> {
        Box::new(Play {
            quic: Cubic::new(Arc::new(CubicConfig::default()), now, mtu),
            window: self.window.clone(),
        })
    }
}

#[derive(Clone)]
struct Play {
    quic: Cubic,
    window: Arc<Window>,
}

impl Controller for Play {
    fn on_sent(&mut self, now: Instant, bytes: u64, number: u64) {
        self.window.in_flight.fetch_add(bytes, Ordering::Relaxed);
        self.quic.on_sent(now, bytes, number);
    }
    fn on_ack(
        &mut self,
        now: Instant,
        sent: Instant,
        bytes: u64,
        limited: bool,
        rtt: &RttEstimator,
    ) {
        if sent >= self.window.file_since() {
            self.window
                .files
                .ack(bytes, now.saturating_duration_since(sent), rtt.get());
        }
        self.window.received(now);
        self.quic.on_ack(now, sent, bytes, limited, rtt);
    }
    fn on_end_acks(&mut self, now: Instant, flight: u64, limited: bool, largest: Option<u64>) {
        self.window.in_flight.store(flight, Ordering::Relaxed);
        self.quic.on_end_acks(now, flight, limited, largest);
    }
    fn on_congestion_event(&mut self, now: Instant, sent: Instant, persistent: bool, lost: u64) {
        if sent >= self.window.file_since() {
            self.window.files.lost(lost);
        }
        self.quic.on_congestion_event(now, sent, persistent, lost);
    }
    fn on_mtu_update(&mut self, mtu: u16) {
        self.quic.on_mtu_update(mtu);
    }
    fn window(&self) -> u64 {
        match self.window.limit.load(Ordering::Relaxed) {
            0 => self.window.files.window(self.quic.window()),
            limit => self.quic.window().min(limit),
        }
    }
    fn initial_window(&self) -> u64 {
        self.quic.initial_window()
    }
    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(self.clone())
    }
    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

#[test]
fn native_stream_quic_only_uses_the_budget_during_play() {
    let factory = Arc::new(Factory::new());
    let c = factory.clone().build(Instant::now(), 1200);
    let migrated = factory.build(Instant::now(), 1200);
    let initial = c.window();
    let state = c.clone_box().into_any().downcast::<Play>().unwrap();
    let migrated_state = migrated.clone_box().into_any().downcast::<Play>().unwrap();
    assert!(Arc::ptr_eq(&state.window, &migrated_state.window));
    let budget = Budget::default();
    state.window.update(&budget, 0);
    let limit = budget.window(0, Class::Urgent, Flight::default()).bytes;
    assert_eq!(c.window(), initial.min(limit));
    assert_eq!(migrated.window(), initial.min(limit));
    assert!(c.window() >= 1200);
    state.window.clear();
    assert_eq!(c.window(), initial);
}
