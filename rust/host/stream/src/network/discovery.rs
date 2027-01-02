//! mDNS discovery lifecycle, restarting registration cleanly across Windows subnet changes.

use anyhow::Result;
use butterpollo_config::config::Config;
use mdns_sd::{IfKind, ServiceDaemon, ServiceInfo};
use std::{
    net::IpAddr,
    sync::{Arc, Condvar, Mutex, PoisonError},
    time::Duration,
};

/// How often mdns-sd re-reads this PC's interfaces on its own: a fallback for the interface and
/// address change notifications below, which have them re-read within a second of a change
/// instead, and covers a notification that could not be registered or missed one.
const DISCOVERY_FALLBACK: u32 = 30;
/// How soon after a change the notification has mdns-sd re-read the interfaces.
const DISCOVERY_SOON: u32 = 1;
/// Bound on waiting for the previous daemon's goodbye packets and socket teardown before
/// starting a replacement.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(2);
/// Pause before retrying a failed restart once Windows finishes settling an interface transition.
const RETRY_DELAY: Duration = Duration::from_millis(250);
/// Backoff schedule when mDNS restart fails after a network/sleep transition so discovery
/// does not stay permanently offline until another OS interface notification fires.
const RECOVERY_BACKOFFS: &[Duration] = &[
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(30),
];

#[derive(Clone)]
struct DiscoverySpec {
    bind: IpAddr,
    only_v6: bool,
    hostname: String,
    #[cfg(target_os = "linux")]
    host_display_name: String,
    instance: String,
    http_port: u16,
}

/// Non-secret live seat list written by `rubylight-seats` (`/run/rubylight/seats-live.json`) so
/// the owner's host announces each active seat on LAN mDNS as `<HostName> – <SeatName>`.
#[cfg(target_os = "linux")]
const SEATS_LIVE_PATH: &str = "/run/rubylight/seats-live.json";
#[cfg(any(target_os = "linux", test))]
const SEATS_LIVE_MAX_BYTES: usize = 4096;
#[cfg(any(target_os = "linux", test))]
const MAX_LIVE_SEATS: usize = 8;

#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
struct LiveSeatEntry {
    name: String,
    base_port: u16,
}

/// Builds a seat mDNS instance label `<= 63` UTF-8 bytes that ALWAYS preserves ` – <SeatName>`
/// and returns `None` if it would collide with the owner's own mDNS instance label (F6).
#[cfg(any(target_os = "linux", test))]
fn seat_mdns_instance(
    host_display_name: &str,
    seat_name: &str,
    owner_instance: &str,
) -> Option<String> {
    const MAX_LABEL_BYTES: usize = 63;
    let seat_name = seat_name.trim();
    if seat_name.is_empty()
        || seat_name.len() > 48
        || seat_name.chars().any(|c| c.is_control() || c == '.')
    {
        return None;
    }
    let suffix = format!(" \u{2013} {seat_name}");
    if suffix.len() >= MAX_LABEL_BYTES {
        return None;
    }
    let host_budget = MAX_LABEL_BYTES - suffix.len();
    let clipped_host =
        rubylight_protocol::launch_curtain::clip(host_display_name, host_budget).trim_end();
    let label = if clipped_host.is_empty() {
        seat_name.to_owned()
    } else {
        format!("{clipped_host}{suffix}")
    };
    (label != owner_instance && label.len() <= MAX_LABEL_BYTES).then_some(label)
}

/// Keeps seat port blocks `[base_port - 5 ..= base_port + 30]` strictly disjoint from the
/// ordinary host's port block `[owner_http_port - 5 ..= owner_http_port + 30]` and within the
/// managed seat range `48100..=48800` (100-port stride).
#[cfg(any(target_os = "linux", test))]
fn seat_port_disjoint_from_owner(owner_http_port: u16, seat_base_port: u16) -> bool {
    if !(48100..=48800).contains(&seat_base_port) || !seat_base_port.is_multiple_of(100) {
        return false;
    }
    let owner_lo = owner_http_port.saturating_sub(5);
    let owner_hi = owner_http_port.saturating_add(30);
    let seat_lo = seat_base_port.saturating_sub(5);
    let seat_hi = seat_base_port.saturating_add(30);
    seat_hi < owner_lo || seat_lo > owner_hi
}

#[cfg(any(target_os = "linux", test))]
fn parse_live_seats(json: &str, owner_http_port: u16) -> Vec<LiveSeatEntry> {
    if json.len() > SEATS_LIVE_MAX_BYTES {
        return Vec::new();
    }
    let Ok(entries) = serde_json::from_str::<Vec<LiveSeatEntry>>(json) else {
        return Vec::new();
    };
    let mut seen_ports = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for e in entries {
        let trimmed = e.name.trim();
        if trimmed.is_empty()
            || trimmed.len() > 48
            || trimmed.chars().any(|c| c.is_control() || c == '.')
            || !seat_port_disjoint_from_owner(owner_http_port, e.base_port)
            || !seen_ports.insert(e.base_port)
        {
            continue;
        }
        out.push(LiveSeatEntry {
            name: trimmed.to_owned(),
            base_port: e.base_port,
        });
        if out.len() >= MAX_LIVE_SEATS {
            break;
        }
    }
    out
}

#[cfg(target_os = "linux")]
fn read_live_seats(owner_http_port: u16) -> Vec<LiveSeatEntry> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let Ok(file) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(SEATS_LIVE_PATH)
    else {
        return Vec::new();
    };
    let Ok(meta) = file.metadata() else {
        return Vec::new();
    };
    if !meta.is_file() || meta.uid() != 0 || meta.len() > SEATS_LIVE_MAX_BYTES as u64 {
        return Vec::new();
    }
    let mut buf = String::new();
    if file
        .take((SEATS_LIVE_MAX_BYTES + 1) as u64)
        .read_to_string(&mut buf)
        .is_err()
    {
        return Vec::new();
    }
    parse_live_seats(&buf, owner_http_port)
}

fn filter_addresses_for(bind: IpAddr, only_v6: bool, addrs: Vec<IpAddr>) -> Vec<IpAddr> {
    let bind = bind.to_canonical();
    let mut filtered: Vec<IpAddr> = addrs
        .into_iter()
        .map(|ip| ip.to_canonical())
        .filter(|ip| {
            if !bind.is_unspecified() {
                *ip == bind
            } else if bind.is_ipv4() {
                ip.is_ipv4()
            } else if only_v6 {
                ip.is_ipv6()
            } else {
                true
            }
        })
        .collect();
    filtered.sort();
    filtered.dedup();
    filtered
}

#[cfg(test)]
fn filter_addresses(bind: IpAddr, addrs: Vec<IpAddr>) -> Vec<IpAddr> {
    filter_addresses_for(bind, false, addrs)
}

/// The addresses to advertise for an unspecified bind: the physical
/// Ethernet/Wi-Fi ones, or every address when this PC has none (an overlay-only
/// machine must still advertise something). A client on the LAN then picks the
/// LAN address instead of a Tailscale/WireGuard one; a client that reaches this
/// PC only through the overlay finds it by the LAN address while on the same LAN,
/// or by an address the user adds by hand.
fn pick_advertise_for(
    bind: IpAddr,
    only_v6: bool,
    physical: &[IpAddr],
    all: &[IpAddr],
) -> Vec<IpAddr> {
    let chosen = filter_addresses_for(bind, only_v6, physical.to_vec());
    if chosen.is_empty() {
        filter_addresses_for(bind, only_v6, all.to_vec())
    } else {
        chosen
    }
}

#[cfg(test)]
fn pick_advertise(bind: IpAddr, physical: &[IpAddr], all: &[IpAddr]) -> Vec<IpAddr> {
    pick_advertise_for(bind, false, physical, all)
}

fn current_addresses(bind: IpAddr, only_v6: bool) -> Option<Vec<IpAddr>> {
    if bind.is_unspecified() {
        let physical = butterpollo_win_io::net::advertise_addresses().unwrap_or_default();
        let all = butterpollo_win_io::net::unicast_addresses().ok()?;
        return Some(pick_advertise_for(bind, only_v6, &physical, &all));
    }
    butterpollo_win_io::net::unicast_addresses()
        .ok()
        .map(|addrs| filter_addresses_for(bind, only_v6, addrs))
}

trait DaemonBackend {
    type Daemon;
    fn start(&self) -> Result<Self::Daemon>;
    fn set_interval(&self, daemon: &Self::Daemon, secs: u32);
    fn shutdown(&self, daemon: Self::Daemon);
    fn addresses(&self) -> Option<Vec<IpAddr>>;
    fn retry_pause(&self);
}

struct MdnsBackend {
    spec: DiscoverySpec,
}

impl DaemonBackend for MdnsBackend {
    type Daemon = ServiceDaemon;

    fn start(&self) -> Result<Self::Daemon> {
        let daemon = ServiceDaemon::new()?;
        let result = (|| -> Result<()> {
            daemon.set_ip_check_interval(DISCOVERY_FALLBACK)?;
            daemon.disable_interface(IfKind::LoopbackV4)?;
            daemon.disable_interface(IfKind::LoopbackV6)?;
            if self.spec.bind.is_ipv4() {
                daemon.disable_interface(IfKind::IPv6)?;
            } else if self.spec.only_v6 {
                daemon.disable_interface(IfKind::IPv4)?;
            }
            // An unspecified bind advertises the physical LAN addresses only
            // (`pick_advertise`): mdns-sd's own auto list would also publish
            // overlay addresses (Tailscale, WireGuard, PPP, Docker). With none —
            // or an explicit bind — the previous behaviour stands.
            let advertise = if self.spec.bind.is_unspecified() {
                current_addresses(self.spec.bind, self.spec.only_v6).unwrap_or_default()
            } else {
                Vec::new()
            };
            if !self.spec.bind.is_unspecified() {
                daemon.disable_interface(IfKind::All)?;
                daemon.enable_interface(IfKind::Addr(self.spec.bind))?;
            } else if !advertise.is_empty() {
                daemon.disable_interface(IfKind::All)?;
                for address in &advertise {
                    daemon.enable_interface(IfKind::Addr(*address))?;
                }
            }
            let addresses = if !self.spec.bind.is_unspecified() {
                self.spec.bind.to_string()
            } else if advertise.is_empty() {
                String::new()
            } else {
                advertise
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            };
            let service = ServiceInfo::new(
                "_nvstream._tcp.local.",
                &self.spec.instance,
                &self.spec.hostname,
                addresses.as_str(),
                self.spec.http_port,
                None,
            )?;
            let service = if self.spec.bind.is_unspecified() && advertise.is_empty() {
                service.enable_addr_auto()
            } else {
                service
            };
            daemon.register(service)?;
            #[cfg(target_os = "linux")]
            {
                let mut seen_instances =
                    std::collections::BTreeSet::from([self.spec.instance.clone()]);
                for seat in read_live_seats(self.spec.http_port) {
                    let Some(seat_instance) = seat_mdns_instance(
                        &self.spec.host_display_name,
                        &seat.name,
                        &self.spec.instance,
                    ) else {
                        continue;
                    };
                    if !seen_instances.insert(seat_instance.clone()) {
                        continue;
                    }
                    // F6: Never propagate seat mDNS errors out of owner discovery start.
                    let Ok(seat_svc) = ServiceInfo::new(
                        "_nvstream._tcp.local.",
                        &seat_instance,
                        &self.spec.hostname,
                        addresses.as_str(),
                        seat.base_port,
                        None,
                    ) else {
                        tracing::warn!(instance = %seat_instance, "skipping invalid Linux seat mDNS record");
                        continue;
                    };
                    let seat_svc = if self.spec.bind.is_unspecified() && advertise.is_empty() {
                        seat_svc.enable_addr_auto()
                    } else {
                        seat_svc
                    };
                    if let Err(err) = daemon.register(seat_svc) {
                        tracing::warn!(%err, instance = %seat_instance, "Linux seat mDNS register failed");
                    } else {
                        tracing::debug!(instance = %seat_instance, port = seat.base_port, "Linux seat mDNS registered");
                    }
                }
            }
            tracing::debug!(instance = %self.spec.instance, "Moonlight discovery registered");
            Ok(())
        })();
        if let Err(error) = result {
            if let Ok(done) = daemon.shutdown() {
                let _ = done.recv_timeout(SHUTDOWN_WAIT);
            }
            return Err(error);
        }
        Ok(daemon)
    }

    fn set_interval(&self, daemon: &Self::Daemon, secs: u32) {
        let _ = daemon.set_ip_check_interval(secs);
    }

    fn shutdown(&self, daemon: Self::Daemon) {
        if let Ok(done) = daemon.shutdown() {
            let _ = done.recv_timeout(SHUTDOWN_WAIT);
        }
    }

    fn addresses(&self) -> Option<Vec<IpAddr>> {
        current_addresses(self.spec.bind, self.spec.only_v6)
    }

    fn retry_pause(&self) {
        std::thread::sleep(RETRY_DELAY);
    }
}

struct Reloader<B: DaemonBackend> {
    backend: B,
    daemon: Option<B::Daemon>,
    addresses: Option<Vec<IpAddr>>,
    instance: String,
}

impl<B: DaemonBackend> Reloader<B> {
    fn on_changed(&mut self) {
        if let Some(daemon) = &self.daemon {
            self.backend.set_interval(daemon, DISCOVERY_SOON);
        }
    }

    /// Reconciles the mDNS daemon with the current addresses. Returns `true` when
    /// restarting failed while addresses exist and a delayed recovery retry is needed.
    fn on_quiet(&mut self) -> bool {
        let Some(now_addrs) = self.backend.addresses() else {
            if let Some(daemon) = &self.daemon {
                self.backend.set_interval(daemon, DISCOVERY_FALLBACK);
            }
            return self.daemon.is_none();
        };
        if self.daemon.is_some() && self.addresses.as_ref() == Some(&now_addrs) {
            if let Some(daemon) = &self.daemon {
                self.backend.set_interval(daemon, DISCOVERY_FALLBACK);
            }
            return false;
        }
        if now_addrs.is_empty() {
            self.addresses = Some(now_addrs);
            if let Some(daemon) = &self.daemon {
                self.backend.set_interval(daemon, DISCOVERY_FALLBACK);
            }
            return false;
        }
        // Shut the previous daemon down completely before starting its replacement so goodbye
        // packets never follow the new announcement.
        if let Some(old) = self.daemon.take() {
            self.backend.shutdown(old);
        }
        let started = self.backend.start().or_else(|_| {
            self.backend.retry_pause();
            self.backend.start()
        });
        match started {
            Ok(fresh) => {
                self.daemon = Some(fresh);
                self.addresses = Some(now_addrs);
                tracing::info!(
                    instance = %self.instance,
                    addresses = ?self.addresses.as_deref().unwrap_or(&[]),
                    "restarted Moonlight discovery after network address change"
                );
                false
            }
            Err(error) => {
                self.addresses = None;
                tracing::warn!(
                    instance = %self.instance,
                    %error,
                    "could not restart Moonlight discovery after network address change; scheduling retry"
                );
                true
            }
        }
    }

    fn shutdown(&mut self) {
        if let Some(old) = self.daemon.take() {
            self.backend.shutdown(old);
        }
    }
}

#[derive(Default)]
struct RetryState {
    stop: bool,
    pending: bool,
    running: bool,
    generation: u64,
    thread: Option<std::thread::JoinHandle<()>>,
}

struct RecoveryRetry {
    state: Mutex<RetryState>,
    wake: Condvar,
}

impl RecoveryRetry {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::default(),
            wake: Condvar::new(),
        })
    }

    fn cancel_pending(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.pending = false;
        state.generation = state.generation.wrapping_add(1);
        self.wake.notify_all();
    }

    fn schedule(self: &Arc<Self>, reloader: Arc<Mutex<Reloader<MdnsBackend>>>) {
        let prev_thread = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.stop {
                return;
            }
            state.pending = true;
            state.generation = state.generation.wrapping_add(1);
            if state.running {
                // Wake the already-running retry loop to reset its backoff schedule.
                self.wake.notify_all();
                return;
            }
            state.running = true;
            state.thread.take()
        };
        if let Some(prev) = prev_thread {
            let _ = prev.join();
        }
        let retry = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("mdns-recovery".into())
            .spawn(move || {
                let mut step = 0usize;
                loop {
                    let current_gen = {
                        let mut state = retry.state.lock().unwrap_or_else(PoisonError::into_inner);
                        if state.stop || !state.pending {
                            state.running = false;
                            return;
                        }
                        let observed_gen = state.generation;
                        let delay = RECOVERY_BACKOFFS[step.min(RECOVERY_BACKOFFS.len() - 1)];
                        let (guard, _) = retry
                            .wake
                            .wait_timeout_while(state, delay, |s| {
                                !s.stop && s.pending && s.generation == observed_gen
                            })
                            .unwrap_or_else(PoisonError::into_inner);
                        state = guard;
                        if state.stop || !state.pending {
                            state.running = false;
                            return;
                        }
                        if state.generation != observed_gen {
                            step = 0;
                            continue;
                        }
                        observed_gen
                    };
                    let needs_more = reloader
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .on_quiet();
                    if !needs_more {
                        let mut state = retry.state.lock().unwrap_or_else(PoisonError::into_inner);
                        if state.generation == current_gen {
                            state.pending = false;
                            state.running = false;
                            return;
                        }
                        step = 0;
                    } else {
                        step = step.saturating_add(1);
                    }
                }
            });
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        match spawned {
            Ok(handle) => {
                if state.stop {
                    drop(state);
                    let _ = handle.join();
                } else {
                    state.thread = Some(handle);
                }
            }
            Err(_) => {
                state.running = false;
                state.pending = false;
            }
        }
    }

    fn shutdown(&self) {
        let thread = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.stop = true;
            state.pending = false;
            self.wake.notify_all();
            state.thread.take()
        };
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }
}

#[cfg(target_os = "linux")]
struct SeatWatch {
    stop: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(target_os = "linux")]
impl SeatWatch {
    fn start(http_port: u16, reloader: Arc<Mutex<Reloader<MdnsBackend>>>) -> Option<Self> {
        // F6: Never spawn a polling thread on single-player Linux hosts without rubylight-seats.
        if !std::path::Path::new("/run/rubylight").is_dir() {
            return None;
        }
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let stop_bg = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("mdns-linux-seats".into())
            .spawn(move || {
                let mut last = read_live_seats(http_port);
                let (lock, cv) = &*stop_bg;
                loop {
                    let guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
                    if *guard {
                        return;
                    }
                    let (guard, _) = cv
                        .wait_timeout(guard, Duration::from_secs(3))
                        .unwrap_or_else(PoisonError::into_inner);
                    if *guard {
                        return;
                    }
                    drop(guard);
                    let now = read_live_seats(http_port);
                    if now != last {
                        last = now;
                        let mut r = reloader.lock().unwrap_or_else(PoisonError::into_inner);
                        r.addresses = None;
                        let _ = r.on_quiet();
                    }
                }
            })
            .ok()?;
        Some(Self {
            stop,
            thread: Some(thread),
        })
    }
}

#[cfg(target_os = "linux")]
impl Drop for SeatWatch {
    fn drop(&mut self) {
        let (lock, cv) = &*self.stop;
        *lock.lock().unwrap_or_else(PoisonError::into_inner) = true;
        cv.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub struct Discovery {
    /// Windows' interface change notification: `None` when Windows refused it, and the daemon's
    /// own interval is the fallback. Dropped before the reloader shuts down, so its worker thread
    /// cannot race or wake a shut-down daemon.
    watch: Option<butterpollo_win_io::net::InterfaceChanges>,
    #[cfg(target_os = "linux")]
    seat_watch: Option<SeatWatch>,
    retry: Arc<RecoveryRetry>,
    reloader: Arc<Mutex<Reloader<MdnsBackend>>>,
}

/// The PC's name as the one DNS label an mDNS service instance has: 63 bytes at most, cut at a
/// character. The daemon leaves out every record with a longer label and reports nothing, so a
/// PC named in 32 Cyrillic or 22 Chinese characters was never found. Clients read the whole
/// name from `/serverinfo`.
fn instance_label(name: &str) -> String {
    const MAX_LABEL_BYTES: usize = 63;
    rubylight_protocol::launch_curtain::clip(name, MAX_LABEL_BYTES)
        .trim_end()
        .to_owned()
}

impl Discovery {
    pub fn start(config: &Config, bind: IpAddr) -> Result<Option<Self>> {
        if !config.boolean("enable_discovery", true) || bind.is_loopback() {
            return Ok(None);
        }
        let hostname = butterpollo_win_io::net::host_name().unwrap_or_else(|| "rubylight".into());
        let hostname = format!(
            "{}.local.",
            hostname.trim_end_matches('.').to_ascii_lowercase()
        );
        let host_display_name = super::host_name(config);
        let instance = instance_label(&host_display_name);
        let spec = DiscoverySpec {
            bind,
            only_v6: !super::listens_ipv4(bind),
            hostname,
            #[cfg(target_os = "linux")]
            host_display_name,
            instance: instance.clone(),
            http_port: config.ports()?.http,
        };
        let backend = MdnsBackend { spec };
        let daemon = backend.start()?;
        let initial_addrs = backend.addresses();
        let reloader = Arc::new(Mutex::new(Reloader {
            backend,
            daemon: Some(daemon),
            addresses: initial_addrs,
            instance,
        }));
        let retry = RecoveryRetry::new();
        let watch = butterpollo_win_io::net::InterfaceChanges::register(
            {
                let reloader = Arc::clone(&reloader);
                let retry = Arc::clone(&retry);
                move || {
                    retry.cancel_pending();
                    reloader
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .on_changed();
                }
            },
            {
                let reloader = Arc::clone(&reloader);
                let retry = Arc::clone(&retry);
                move || {
                    let needs_retry = reloader
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .on_quiet();
                    if needs_retry {
                        retry.schedule(Arc::clone(&reloader));
                    } else {
                        retry.cancel_pending();
                    }
                }
            },
        );
        if watch.is_none() {
            tracing::warn!(
                "interface change notifications are unavailable; Moonlight discovery re-reads the interfaces on its own timer instead"
            );
        }
        #[cfg(target_os = "linux")]
        let seat_watch = SeatWatch::start(config.ports()?.http, Arc::clone(&reloader));
        Ok(Some(Self {
            watch,
            #[cfg(target_os = "linux")]
            seat_watch,
            retry,
            reloader,
        }))
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        // Drop the interface watcher first so no new retries can be scheduled, then stop any
        // active recovery thread before locking and shutting down the daemon.
        self.watch = None;
        #[cfg(target_os = "linux")]
        {
            self.seat_watch = None;
        }
        self.retry.shutdown();
        self.reloader
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::anyhow;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    #[derive(Debug, PartialEq, Eq)]
    enum Event {
        Start(u32),
        Interval(u32, u32),
        Shutdown(u32),
        RetryPause,
    }

    struct FakeBackend {
        next_id: RefCell<u32>,
        addrs: RefCell<Option<Vec<IpAddr>>>,
        start_results: RefCell<VecDeque<Result<()>>>,
        events: RefCell<Vec<Event>>,
    }

    impl FakeBackend {
        fn new(addrs: Option<Vec<IpAddr>>) -> Self {
            Self {
                next_id: RefCell::new(1),
                addrs: RefCell::new(addrs),
                start_results: RefCell::new(VecDeque::new()),
                events: RefCell::new(Vec::new()),
            }
        }
    }

    impl DaemonBackend for FakeBackend {
        type Daemon = u32;

        fn start(&self) -> Result<u32> {
            if let Some(Err(error)) = self.start_results.borrow_mut().pop_front() {
                return Err(error);
            }
            let mut next = self.next_id.borrow_mut();
            let id = *next;
            *next += 1;
            self.events.borrow_mut().push(Event::Start(id));
            Ok(id)
        }

        fn set_interval(&self, daemon: &u32, secs: u32) {
            self.events
                .borrow_mut()
                .push(Event::Interval(*daemon, secs));
        }

        fn shutdown(&self, daemon: u32) {
            self.events.borrow_mut().push(Event::Shutdown(daemon));
        }

        fn addresses(&self) -> Option<Vec<IpAddr>> {
            self.addrs.borrow().clone()
        }

        fn retry_pause(&self) {
            self.events.borrow_mut().push(Event::RetryPause);
        }
    }

    fn ips(list: &[&str]) -> Option<Vec<IpAddr>> {
        Some(list.iter().map(|s| s.parse().unwrap()).collect())
    }

    #[test]
    fn a_long_name_is_cut_to_one_dns_label_at_a_character() {
        for name in ["PC", "Dr. Smith's PC", &"a".repeat(63), &"я".repeat(31)] {
            assert_eq!(instance_label(name), *name);
        }
        assert_eq!(instance_label(&"a".repeat(64)), "a".repeat(63));
        // 32 letters are 64 bytes; the 63rd is the middle of the last one.
        assert_eq!(instance_label(&"я".repeat(32)), "я".repeat(31));
        assert_eq!(instance_label(&"电".repeat(22)), "电".repeat(21));
        assert_eq!(instance_label(&"🎮".repeat(50)), "🎮".repeat(15));
        assert_eq!(
            instance_label(&format!("{} b", "a".repeat(62))),
            "a".repeat(62)
        );
    }

    #[test]
    fn unchanged_addresses_restore_fallback_without_restarting() {
        let initial = ips(&["172.16.225.121"]);
        let backend = FakeBackend::new(initial.clone());
        let daemon = backend.start().unwrap();
        let mut reloader = Reloader {
            backend,
            daemon: Some(daemon),
            addresses: initial,
            instance: "test".into(),
        };
        reloader.on_changed();
        reloader.on_quiet();
        assert_eq!(reloader.daemon, Some(1));
        assert_eq!(
            *reloader.backend.events.borrow(),
            vec![
                Event::Start(1),
                Event::Interval(1, DISCOVERY_SOON),
                Event::Interval(1, DISCOVERY_FALLBACK),
            ]
        );
    }

    #[test]
    fn hotspot_disconnect_then_new_subnet_restarts_after_shutdown() {
        let backend = FakeBackend::new(ips(&["172.16.225.121"]));
        let daemon = backend.start().unwrap();
        let mut reloader = Reloader {
            backend,
            daemon: Some(daemon),
            addresses: ips(&["172.16.225.121"]),
            instance: "test".into(),
        };

        // Disconnect clears local addresses without spawning a premature restart.
        *reloader.backend.addrs.borrow_mut() = Some(Vec::new());
        reloader.on_changed();
        reloader.on_quiet();
        assert_eq!(reloader.daemon, Some(1));
        assert_eq!(reloader.addresses, Some(Vec::new()));

        // Reconnect on the new Android hotspot subnet shuts down old before starting new.
        *reloader.backend.addrs.borrow_mut() = ips(&["192.168.186.121"]);
        reloader.on_changed();
        reloader.on_quiet();
        assert_eq!(reloader.daemon, Some(2));
        assert_eq!(reloader.addresses, ips(&["192.168.186.121"]));
        assert_eq!(
            *reloader.backend.events.borrow(),
            vec![
                Event::Start(1),
                Event::Interval(1, DISCOVERY_SOON),
                Event::Interval(1, DISCOVERY_FALLBACK),
                Event::Interval(1, DISCOVERY_SOON),
                Event::Shutdown(1),
                Event::Start(2),
            ]
        );
    }

    #[test]
    fn direct_subnet_switch_restarts_after_shutdown() {
        let backend = FakeBackend::new(ips(&["172.16.225.121"]));
        let daemon = backend.start().unwrap();
        let mut reloader = Reloader {
            backend,
            daemon: Some(daemon),
            addresses: ips(&["172.16.225.121"]),
            instance: "test".into(),
        };

        *reloader.backend.addrs.borrow_mut() = ips(&["172.31.225.121"]);
        reloader.on_changed();
        reloader.on_quiet();
        assert_eq!(reloader.daemon, Some(2));
        assert_eq!(reloader.addresses, ips(&["172.31.225.121"]));
        assert_eq!(
            *reloader.backend.events.borrow(),
            vec![
                Event::Start(1),
                Event::Interval(1, DISCOVERY_SOON),
                Event::Shutdown(1),
                Event::Start(2),
            ]
        );
    }

    #[test]
    fn start_failure_clears_addresses_and_recovers_on_next_change() {
        let backend = FakeBackend::new(ips(&["172.16.225.121"]));
        let daemon = backend.start().unwrap();
        let mut reloader = Reloader {
            backend,
            daemon: Some(daemon),
            addresses: ips(&["172.16.225.121"]),
            instance: "test".into(),
        };

        *reloader.backend.addrs.borrow_mut() = ips(&["192.168.186.121"]);
        reloader.backend.start_results.borrow_mut().extend([
            Err(anyhow!("busy 1")),
            Err(anyhow!("busy 2")),
            Ok(()),
        ]);
        reloader.on_quiet();
        assert_eq!(reloader.daemon, None);
        assert_eq!(reloader.addresses, None);

        // Next quiet event with the same subnet recovers because addresses were cleared.
        reloader.on_quiet();
        assert_eq!(reloader.daemon, Some(2));
        assert_eq!(reloader.addresses, ips(&["192.168.186.121"]));
        assert_eq!(
            *reloader.backend.events.borrow(),
            vec![
                Event::Start(1),
                Event::Shutdown(1),
                Event::RetryPause,
                Event::Start(2),
            ]
        );
    }

    #[test]
    fn filter_addresses_respects_bind_canonicalizes_and_dedups() {
        let raw: Vec<IpAddr> = vec![
            "192.168.6.2".parse().unwrap(),
            "::ffff:192.168.6.2".parse().unwrap(),
            "172.31.225.121".parse().unwrap(),
            "2001:db8::1".parse().unwrap(),
        ];
        assert_eq!(
            Some(filter_addresses("0.0.0.0".parse().unwrap(), raw.clone())),
            ips(&["172.31.225.121", "192.168.6.2"])
        );
        assert_eq!(
            Some(filter_addresses("::".parse().unwrap(), raw.clone())),
            ips(&["172.31.225.121", "192.168.6.2", "2001:db8::1"])
        );
        assert_eq!(
            Some(filter_addresses("172.31.225.121".parse().unwrap(), raw)),
            ips(&["172.31.225.121"])
        );
    }

    #[test]
    fn advertise_prefers_physical_and_falls_back_when_there_is_none() {
        let all: Vec<IpAddr> = vec![
            "192.168.1.5".parse().unwrap(),
            "100.64.0.5".parse().unwrap(),
            "2001:db8::5".parse().unwrap(),
        ];
        let physical: Vec<IpAddr> = vec![
            "192.168.1.5".parse().unwrap(),
            "2001:db8::5".parse().unwrap(),
        ];
        // Physical addresses win over the overlay one.
        assert_eq!(
            pick_advertise("::".parse().unwrap(), &physical, &all),
            vec![
                "192.168.1.5".parse::<IpAddr>().unwrap(),
                "2001:db8::5".parse().unwrap()
            ]
        );
        // An IPv4 bind keeps IPv6 physical addresses out.
        assert_eq!(
            pick_advertise("0.0.0.0".parse().unwrap(), &physical, &all),
            vec!["192.168.1.5".parse::<IpAddr>().unwrap()]
        );
        // No physical adapter: everything, as before.
        assert_eq!(
            pick_advertise("::".parse().unwrap(), &[], &all),
            vec![
                "100.64.0.5".parse::<IpAddr>().unwrap(),
                "192.168.1.5".parse().unwrap(),
                "2001:db8::5".parse().unwrap()
            ]
        );
        // An explicit bind still narrows to itself.
        assert_eq!(
            pick_advertise("100.64.0.5".parse().unwrap(), &physical, &all),
            vec!["100.64.0.5".parse::<IpAddr>().unwrap()]
        );
    }

    #[test]
    fn linux_seat_mdns_names_and_port_separation_guard() {
        assert_eq!(
            seat_mdns_instance("Living Room PC", "Seat 2", "Living Room PC").as_deref(),
            Some("Living Room PC \u{2013} Seat 2")
        );
        // F6: Long host name reserves room for ` – Seat 2` inside 63 bytes so it NEVER collides
        // with the owner's own mDNS instance label.
        let long_host = "A".repeat(62);
        let owner = instance_label(&long_host);
        let seat_lbl = seat_mdns_instance(&long_host, "Seat 2", &owner).unwrap();
        assert!(seat_lbl.len() <= 63);
        assert!(seat_lbl.ends_with(" \u{2013} Seat 2"));
        assert_ne!(seat_lbl, owner);
        // Dots and control chars rejected (DNS label injection, F6).
        assert!(seat_mdns_instance("Living Room PC", "evil.local", "Living Room PC").is_none());
        assert!(seat_mdns_instance("Living Room PC", "bad\nname", "Living Room PC").is_none());

        // Ordinary Rubylight (47989 -> 47984..=48010) never overlaps Seat 1..8 (48100..=48800).
        assert!(seat_port_disjoint_from_owner(47989, 48100));
        assert!(seat_port_disjoint_from_owner(47989, 48800));
        assert!(!seat_port_disjoint_from_owner(48100, 48100));
        assert!(!seat_port_disjoint_from_owner(48095, 48100));
        assert!(seat_port_disjoint_from_owner(48100, 48200));
        assert!(!seat_port_disjoint_from_owner(47989, 47989));

        // F6: Oversized JSON (>4096 B), dots, duplicate ports, and >8 entries are rejected/capped.
        assert!(parse_live_seats(&" ".repeat(SEATS_LIVE_MAX_BYTES + 1), 47989).is_empty());
        let seats = parse_live_seats(
            r#"[
                {"name":"Seat 1","base_port":48100},
                {"name":"Dup 1","base_port":48100},
                {"name":"bad.dot","base_port":48200},
                {"name":"Seat 3","base_port":48300}
            ]"#,
            48100,
        );
        assert_eq!(seats.len(), 1);
        assert_eq!(seats[0].name, "Seat 3");
        assert_eq!(seats[0].base_port, 48300);
    }
}
