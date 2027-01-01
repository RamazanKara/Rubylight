//! USB forwarding: a device plugged into the client, attached to this host through
//! usbip-win2's virtual host controller.
//!
//! The client asks on the control stream (0x553A). The host checks the setting, whether this
//! device may ([`Rules`]), the driver, the device limit and how often it asked, and answers with
//! a token that opens the native API's USB tunnel once, within 30 s, from the certificate that
//! asked. While the PC is locked the answer waits until somebody signs in. Over the tunnel the
//! client serves the device as a USB/IP server. The host first reads the device's own
//! descriptors and refuses a network adapter its owner did not allow. Then it relays the device
//! to the driver on a loopback port, checking the framing on the way, so a client can't hand the
//! kernel driver malformed USB/IP. An attachment ends when the client or the console detaches
//! it, when either end of the relay closes, and with its stream. A device that comes along
//! with a stream may be asked for before it ([`ahead`]).

use anyhow::{Context, Result};
use butterpollo_session::{state::Client, usbip_doctor::Driver};
use rubylight_native_api::usb::TOKEN_TTL_SECS;
use rubylight_protocol::{
    usb::{TOKEN_BYTES, USB_WAITING_VERSION, UsbMessage, UsbReason, UsbState},
    usbip as wire,
};
use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Notify;

mod ahead;
mod description;
mod relay;
mod screen;
pub use relay::Attached;

/// How long a look at the driver holds: it reads the registry, the services and the devices, and
/// the control thread asks on every attach request.
const READY_FOR: Duration = Duration::from_secs(10);
/// How long the control loop waits to hear whether the PC is locked; it usually takes under a
/// millisecond. After that the request waits as on a locked PC and the next pass looks again.
/// Tests ask a made-up PC and need its answer, however busy the real one is.
const LOCK_WAIT: Duration = if cfg!(any(test, feature = "test-support")) {
    Duration::from_secs(10)
} else {
    Duration::from_millis(50)
};
/// How many devices one client may ask for within [`ATTEMPTS_WITHIN`]: a hub full at the start of
/// a stream and some plugging about, not a program trying one description after the other.
const ATTEMPTS: usize = 20;
const ATTEMPTS_WITHIN: Duration = Duration::from_secs(60);

/// What this host lets the sender of a message do, read when the message arrives.
#[derive(Clone, Copy, Debug)]
pub struct Rules {
    /// `usb_forwarding`.
    pub enabled: bool,
    /// Whether this client may use USB devices here, a guest's grant included.
    pub permitted: bool,
    /// `usb_max_devices`.
    pub limit: u8,
    /// `usb_network_adapters`.
    pub network_adapters: bool,
}
impl Rules {
    /// The PC's settings now, for a client that may (`permitted`).
    pub fn now(h: &crate::state::Shared, permitted: bool) -> Self {
        let config = h.config.read().unwrap_or_else(PoisonError::into_inner);
        Self {
            enabled: config.usb_forwarding(),
            permitted,
            limit: config.usb_max_devices(),
            network_adapters: config.usb_network_adapters(),
        }
    }
}

/// This PC's USB/IP driver and its lock screen; tests swap in a fake.
pub trait Vhci: Send + Sync {
    /// Whether the PC is locked, or shows its sign-in screen. May block.
    fn locked(&self) -> bool;
    /// Whether Rubylight ships a driver it can install here.
    fn installable(&self) -> bool;
    /// Installs or repairs the driver Rubylight ships; an error unless it works then, if only once
    /// the PC restarted.
    fn install(&self, h: &crate::state::Shared) -> Result<()>;
    /// What the doctor finds the driver good for.
    fn driver(&self) -> Driver;
    /// Whether a restart of the PC is the first thing to try when the driver fails.
    fn restart_may_help(&self) -> bool {
        false
    }
    /// Whether the connection from `peer` to the relay listening at `relay` is the driver's:
    /// any process on the PC can reach a loopback port.
    fn is_driver(&self, peer: SocketAddr, relay: SocketAddr) -> Result<bool>;
    /// Attaches `busid` from the USB/IP server on 127.0.0.1:`tcp_port` and returns the hub
    /// port. Blocks until the driver imported the device or failed.
    fn attach(&self, tcp_port: u16, busid: &str) -> Result<u32>;
    /// Whether programs can use the attached device of this model. The driver has it a moment
    /// before the PC has read and started it. True as well when the PC does not say.
    fn started(&self, _vid: u16, _pid: u16) -> bool {
        true
    }
    /// Unplugs hub `port` and stops the driver attaching the device again.
    fn detach(&self, port: u32, tcp_port: u16, busid: &str) -> Result<()>;
    /// Stops the driver attaching the device again when its hub port is unknown.
    fn stop(&self, tcp_port: u16, busid: &str) -> Result<()>;
}

/// usbip-win2, looked up on every use: installing it needs no host restart.
struct Usbip;
impl Vhci for Usbip {
    fn installable(&self) -> bool {
        cfg!(windows)
    }
    fn install(&self, h: &crate::state::Shared) -> Result<()> {
        crate::usb_doctor::install(h)
    }
    fn locked(&self) -> bool {
        butterpollo_win_io::process::session_locked().unwrap_or_else(|error| {
            // Windows always knows about a signed-in user. A Linux host without a login manager
            // and a screen saver has no lock screen to wait for.
            tracing::debug!(error = %format!("{error:#}"), "no lock state for USB devices");
            cfg!(not(target_os = "linux"))
        })
    }
    fn driver(&self) -> Driver {
        crate::usb_doctor::driver()
    }
    fn restart_may_help(&self) -> bool {
        crate::usb_doctor::restart_may_help()
    }
    fn is_driver(&self, peer: SocketAddr, relay: SocketAddr) -> Result<bool> {
        butterpollo_win_io::input::UsbipDriver::connected(peer, relay)
    }
    fn attach(&self, tcp_port: u16, busid: &str) -> Result<u32> {
        usbip()?.attach(tcp_port, busid)
    }
    #[cfg(windows)]
    fn started(&self, vid: u16, pid: u16) -> bool {
        butterpollo_win_io::input::UsbipDriver::started(vid, pid)
    }
    fn detach(&self, port: u32, tcp_port: u16, busid: &str) -> Result<()> {
        // A seat change can revoke permission to attach. Closing an owned
        // socket must still work without reopening a privileged control node.
        #[cfg(target_os = "linux")]
        return butterpollo_win_io::input::UsbipDriver::close_owned(tcp_port, busid, Some(port));
        #[cfg(any(windows, target_os = "macos"))]
        usbip()?.detach(port, tcp_port, busid)
    }
    fn stop(&self, tcp_port: u16, busid: &str) -> Result<()> {
        // A seat change can revoke permission to attach. Closing an owned
        // socket must still work without reopening a privileged control node.
        #[cfg(target_os = "linux")]
        return butterpollo_win_io::input::UsbipDriver::close_owned(tcp_port, busid, None);
        #[cfg(any(windows, target_os = "macos"))]
        usbip()?.stop(tcp_port, busid)
    }
}

/// Unplugs hub `port`, or stops the driver attaching the device again when no port is known.
fn unplug(vhci: &dyn Vhci, port: Option<u32>, tcp_port: u16, busid: &str) -> Result<()> {
    match port {
        Some(port) => vhci.detach(port, tcp_port, busid),
        None => vhci.stop(tcp_port, busid),
    }
}
fn usbip() -> Result<butterpollo_win_io::input::UsbipDriver> {
    butterpollo_win_io::input::UsbipDriver::find()
        .context("the USB/IP virtual controller is not available")
}

/// The devices clients forward to this host.
pub struct UsbForwarding {
    vhci: Mutex<Arc<dyn Vhci>>,
    /// The last look at the driver: when it was and what it found.
    checked: Mutex<Option<(Instant, Driver)>>,
    registry: Mutex<Registry>,
    screen: Arc<screen::Screen>,
    /// Whether a message may wait for some session's client, read without the
    /// lock: the control loop takes the lock only when this says so. Set under
    /// the registry lock wherever a message is queued, and cleared under it by
    /// `take` when nothing waits for anyone, so a message cannot land behind
    /// the clear.
    queued: AtomicBool,
    /// Notified whenever the last in-flight attachment finishes or is removed.
    drained: Notify,
}
impl Default for UsbForwarding {
    fn default() -> Self {
        Self {
            vhci: Mutex::new(Arc::new(Usbip)),
            checked: Mutex::default(),
            registry: Mutex::default(),
            screen: Arc::default(),
            queued: AtomicBool::new(false),
            drained: Notify::new(),
        }
    }
}

impl UsbForwarding {
    /// Forgets the last look at the driver, so that a freshly repaired or installed one counts at
    /// once.
    pub fn invalidate_driver_cache(&self) {
        *self.checked.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

#[derive(Default)]
struct Registry {
    next: u64,
    attachments: Vec<Attachment>,
    /// Messages for each session's client, which its control loop sends.
    outbox: std::collections::HashMap<String, Vec<UsbMessage>>,
    /// The message version of each session's client that asked for a device.
    versions: std::collections::HashMap<String, u8>,
    /// When each client, by its certificate, asked for a device lately.
    attempts: std::collections::HashMap<String, Vec<Instant>>,
    /// The devices brought before their stream, by the id of the client.
    ahead: ahead::Table,
}
impl Registry {
    /// Notes an attempt of `cert`; false when it had [`ATTEMPTS`] of them lately.
    fn attempt(&mut self, cert: &str, now: Instant) -> bool {
        self.attempts.retain(|_, at| {
            at.retain(|at| now.saturating_duration_since(*at) < ATTEMPTS_WITHIN);
            !at.is_empty()
        });
        let at = self.attempts.entry(cert.to_owned()).or_default();
        let allowed = at.len() < ATTEMPTS;
        if allowed {
            at.push(now);
        }
        allowed
    }
    fn queue(&mut self, session: &str, messages: impl IntoIterator<Item = UsbMessage>) {
        let mut messages = messages.into_iter().peekable();
        if messages.peek().is_some() {
            self.outbox
                .entry(session.to_owned())
                .or_default()
                .extend(messages);
        }
    }
    fn index(&self, id: u64) -> Option<usize> {
        self.attachments.iter().position(|a| a.id == id)
    }
    fn has_in_flight(&self) -> bool {
        self.attachments
            .iter()
            .any(|a| !matches!(a.stage, Stage::Stuck { .. }))
    }
    /// Ends attachment `id`: at once while it waits for its tunnel, else through its relay.
    /// `notice` goes to the client once it is detached.
    fn end(&mut self, id: u64, notice: Vec<UsbMessage>) -> bool {
        let Some(index) = self.index(id) else {
            return false;
        };
        match self.attachments[index].stage {
            Stage::Held | Stage::Pending { .. } => {
                let attachment = self.attachments.remove(index);
                tracing::info!(device = %attachment.device.name, client = %attachment.client, "USB attachment withdrawn before its tunnel opened");
                self.queue(&attachment.session, notice);
            }
            // Its relay is gone; only the console's retry detaches it.
            Stage::Stuck { .. } => {}
            Stage::Opening | Stage::Attached { .. } => {
                let attachment = &mut self.attachments[index];
                if attachment.ending.is_none() {
                    attachment.ending = Some(notice);
                    attachment.stopped.store(true, Ordering::Release);
                    attachment.stop.notify_one();
                }
            }
        }
        true
    }
}

struct Attachment {
    id: u64,
    session: String,
    /// The certificate of the device that asked: only it opens the tunnel.
    cert: String,
    client: String,
    request_id: u32,
    device: Requested,
    /// `usb_network_adapters` when it asked.
    network_adapters: bool,
    /// Whether it is one, once its description was read.
    is_network: bool,
    token: [u8; TOKEN_BYTES],
    stage: Stage,
    since: SystemTime,
    /// Wakes the relay to end the attachment.
    stop: Arc<Notify>,
    /// Set before `stop.notify_one()` so `open()` detects stops that fired before
    /// the relay began awaiting `stop.notified()`.
    stopped: Arc<AtomicBool>,
    /// Set once something ended it: what to tell the client when the relay is done.
    ending: Option<Vec<UsbMessage>>,
    /// Why the driver kept it, for the console.
    error: Option<String>,
}

/// The device as the client described it; `class` as the device itself says once that was read.
#[derive(Clone, Debug)]
struct Requested {
    vid: u16,
    pid: u16,
    class: u8,
    speed: u8,
    busid: String,
    name: String,
}

#[derive(Clone, Copy)]
enum Stage {
    /// Asked for while the PC was locked: its token goes out once somebody signs in.
    Held,
    Pending {
        expires: Instant,
    },
    Opening,
    Attached {
        port: u32,
    },
    /// The relay ended but the driver kept the device; the console retries the detach. It
    /// counts against the limit: it holds a hub port.
    Stuck {
        port: Option<u32>,
        tcp_port: u16,
    },
}

impl Stage {
    fn pending(now: Instant) -> Self {
        Self::Pending {
            expires: now + Duration::from_secs(TOKEN_TTL_SECS),
        }
    }
    /// Whether nothing of the device is open yet: it ends by being forgotten.
    fn is_waiting(self) -> bool {
        matches!(self, Self::Held | Self::Pending { .. })
    }
}

/// An attachment as the console lists it.
#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
pub struct Listed {
    pub id: u64,
    pub client: String,
    pub name: String,
    pub vid: u16,
    pub pid: u16,
    pub class: u8,
    pub speed: u8,
    pub busid: String,
    /// `locked` until somebody signs in, `waiting` for the tunnel, `opening`, `attached`, `detaching`, or `detach_failed` when the
    /// driver kept it (detaching it again retries).
    pub state: &'static str,
    /// The driver's hub port once attached.
    pub port: Option<u32>,
    pub since_unix_ms: u64,
    /// Why the detach failed.
    pub error: Option<String>,
}

/// Why a tunnel token opens nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Unknown, expired, or another device's.
    Unknown,
    /// Already used.
    Used,
}

/// A claimed token: the attachment whose relay the tunnel carries.
#[derive(Debug)]
pub struct Opened {
    id: u64,
    request_id: u32,
    device: Requested,
    network_adapters: bool,
    client: String,
    stop: Arc<Notify>,
    stopped: Arc<AtomicBool>,
}

fn status(request_id: u32, state: UsbState, reason: UsbReason) -> UsbMessage {
    UsbMessage::Status {
        request_id,
        state,
        reason,
    }
}

/// Compares tokens in constant time.
fn same(a: &[u8; TOKEN_BYTES], b: &[u8; TOKEN_BYTES]) -> bool {
    a.iter().zip(b).fold(0, |differ, (a, b)| differ | (a ^ b)) == 0
}

impl UsbForwarding {
    fn registry(&self) -> MutexGuard<'_, Registry> {
        self.registry.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn unlock_and_notify(&self, registry: MutexGuard<'_, Registry>) {
        let drained = !registry.has_in_flight();
        drop(registry);
        if drained {
            self.drained.notify_waiters();
        }
    }
    pub(super) fn cancel_unsettled(&self, id: u64) {
        let mut registry = self.registry();
        if let Some(index) = registry.index(id) {
            registry.attachments.remove(index);
        }
        self.unlock_and_notify(registry);
    }
    /// Waits up to `timeout` until every pending, opening, or attached USB/IP
    /// attachment has finished detaching and cleared (stuck driver entries are
    /// not actively relayed and do not block). Returns `true` if drained.
    pub async fn wait_drained(&self, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let notified = self.drained.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !self.registry().has_in_flight() {
                return true;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return !self.registry().has_in_flight();
            }
        }
    }
    /// Marks a message as waiting, with release, under the registry lock: a
    /// take that empties the outbox clears it under the same lock, so nothing
    /// queued can hide behind the clear.
    fn mark_queued(&self) {
        self.queued.store(true, Ordering::Release);
    }
    /// Whether the control loop should look for a message.
    pub fn queued(&self) -> bool {
        self.queued.load(Ordering::Acquire)
    }
    fn vhci(&self) -> Arc<dyn Vhci> {
        self.vhci
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_vhci(&self, vhci: Arc<dyn Vhci>) {
        *self.vhci.lock().unwrap() = vhci;
        *self.checked.lock().unwrap() = None;
    }

    pub(crate) fn installable(&self) -> bool {
        self.vhci().installable()
    }

    /// Whether a restart of the PC is the first thing to try if a device does not appear.
    pub fn restart_may_help(&self) -> bool {
        self.vhci().restart_may_help()
    }

    /// Installs the driver, which works then, if only once the PC restarted.
    pub(crate) fn install(&self, h: &crate::state::Shared) -> Result<()> {
        let installed = self.vhci().install(h);
        self.invalidate_driver_cache();
        installed
    }

    /// Whether the USB/IP driver takes devices.
    pub fn ready(&self) -> bool {
        self.driver() == Driver::Works
    }

    /// What the USB/IP driver is good for, looked at every [`READY_FOR`] at most.
    pub(crate) fn driver(&self) -> Driver {
        let mut checked = self.checked.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        match *checked {
            Some((at, driver)) if now.duration_since(at) < READY_FOR => driver,
            _ => {
                let driver = self.vhci().driver();
                *checked = Some((now, driver));
                driver
            }
        }
    }

    /// A 0x553A message of `version` from the client of `session`.
    pub fn on_message(
        &self,
        session: &str,
        client: &Client,
        version: u8,
        rules: Rules,
        message: UsbMessage,
    ) {
        self.message(session, client, (version, rules, message), LOCK_WAIT);
    }

    /// [`Self::on_message`] for a caller that can wait `lock_wait` to hear whether the PC is locked.
    fn message(
        &self,
        session: &str,
        client: &Client,
        (version, rules, message): (u8, Rules, UsbMessage),
        lock_wait: Duration,
    ) {
        match message {
            UsbMessage::AttachRequest {
                request_id,
                vid,
                pid,
                class,
                speed,
                busid,
                name,
            } => {
                let refusal = if !rules.enabled {
                    Some(UsbReason::Disabled)
                } else if !rules.permitted {
                    Some(UsbReason::Permission)
                } else if !wire::valid_busid(&busid) {
                    Some(UsbReason::DeviceError)
                } else if !self.ready() {
                    Some(UsbReason::Driver)
                } else {
                    None
                };
                let locked = refusal.is_none() && self.screen.locked(self.vhci(), lock_wait);
                let mut registry = self.registry();
                registry.versions.insert(session.to_owned(), version);
                if registry
                    .attachments
                    .iter()
                    .any(|a| a.session == session && a.request_id == request_id)
                {
                    tracing::warn!(client = %client.name, request_id, "USB attach request repeats a request id; ignored");
                    return;
                }
                let refusal = refusal
                    // An app from before the waiting would hold on to the device meanwhile, and a
                    // keyboard it holds is dead for the stream: it hears at once that it is not taken.
                    .or((locked && version < USB_WAITING_VERSION).then_some(UsbReason::Locked))
                    .or_else(|| {
                        let allowed = registry.attempt(&client.cert, Instant::now());
                        (!allowed).then_some(UsbReason::TooMany)
                    })
                    .or_else(|| {
                        let full = registry.attachments.len() >= usize::from(rules.limit);
                        full.then_some(UsbReason::Limit)
                    });
                if let Some(reason) = refusal {
                    tracing::warn!(client = %client.name, device = %name, vid = format_args!("{vid:04x}"), pid = format_args!("{pid:04x}"), ?reason, "USB attach refused");
                    registry.queue(session, [status(request_id, UsbState::Refused, reason)]);
                    self.mark_queued();
                    return;
                }
                tracing::info!(client = %client.name, device = %name, vid = format_args!("{vid:04x}"), pid = format_args!("{pid:04x}"), %busid, locked, "USB attach requested");
                let token: [u8; TOKEN_BYTES] = rand::random();
                registry.next += 1;
                let id = registry.next;
                registry.attachments.push(Attachment {
                    id,
                    session: session.to_owned(),
                    cert: client.cert.clone(),
                    client: client.name.clone(),
                    request_id,
                    device: Requested {
                        vid,
                        pid,
                        class,
                        speed,
                        busid,
                        name,
                    },
                    network_adapters: rules.network_adapters,
                    is_network: false,
                    token,
                    stage: if locked {
                        Stage::Held
                    } else {
                        Stage::pending(Instant::now())
                    },
                    since: SystemTime::now(),
                    stop: Arc::default(),
                    stopped: Arc::new(AtomicBool::new(false)),
                    ending: None,
                    error: None,
                });
                registry.queue(
                    session,
                    [if locked {
                        status(request_id, UsbState::Waiting, UsbReason::Locked)
                    } else {
                        UsbMessage::TunnelReady { request_id, token }
                    }],
                );
                self.mark_queued();
            }
            UsbMessage::Detach { request_id } => {
                let mut registry = self.registry();
                let found = registry
                    .attachments
                    .iter()
                    .find(|a| a.session == session && a.request_id == request_id)
                    .map(|a| a.id);
                match found {
                    Some(id) => {
                        tracing::info!(client = %client.name, request_id, "USB detach requested by the client");
                        registry.end(
                            id,
                            vec![status(request_id, UsbState::Detached, UsbReason::None)],
                        );
                        self.mark_queued();
                        self.unlock_and_notify(registry);
                    }
                    None => tracing::debug!(request_id, "USB detach for no attachment"),
                }
            }
            other => tracing::debug!(?other, "USB message only a host sends"),
        }
    }

    /// Hands `session` the tokens it waits for once the PC is unlocked.
    fn release_held(&self, session: &str, now: Instant) {
        let held = |a: &&mut Attachment| a.session == session && matches!(a.stage, Stage::Held);
        if !self.registry().attachments.iter_mut().any(|a| held(&a))
            || self.screen.locked(self.vhci(), Duration::ZERO)
        {
            return;
        }
        let mut registry = self.registry();
        let mut ready = Vec::new();
        for attachment in registry.attachments.iter_mut().filter(held) {
            attachment.stage = Stage::pending(now);
            tracing::info!(client = %attachment.client, device = %attachment.device.name, "the PC is unlocked: its USB tunnel may open");
            ready.push(UsbMessage::TunnelReady {
                request_id: attachment.request_id,
                token: attachment.token,
            });
        }
        registry.queue(session, ready);
    }

    /// What to send the client of `session` now. Reports tokens that ran out first.
    pub fn take(&self, session: &str, now: Instant) -> Vec<UsbMessage> {
        self.release_held(session, now);
        let mut registry = self.registry();
        if registry.attachments.is_empty() && registry.outbox.is_empty() {
            self.queued.store(false, Ordering::Release);
            return Vec::new();
        }
        let mut expired = Vec::new();
        registry.attachments.retain(|a| {
            let gone = a.session == session
                && matches!(a.stage, Stage::Pending { expires } if expires <= now);
            if gone {
                tracing::warn!(client = %a.client, device = %a.device.name, "USB tunnel not opened in time");
                expired.push(status(
                    a.request_id,
                    UsbState::Failed,
                    UsbReason::TunnelTimeout,
                ));
            }
            !gone
        });
        registry.queue(session, expired);
        let messages = registry.outbox.remove(session).unwrap_or_default();
        let version = registry.versions.get(session).copied().unwrap_or(1);
        // Nothing waits for anyone once every outbox is empty and no tunnel is
        // still to open; a token that is still pending would have to be
        // reported when it runs out.
        if registry.outbox.is_empty() && !registry.attachments.iter().any(|a| a.stage.is_waiting())
        {
            self.queued.store(false, Ordering::Release);
        }
        self.unlock_and_notify(registry);
        messages
            .into_iter()
            .filter_map(|message| message.for_version(version))
            .collect()
    }

    /// `session` ended or disconnected: detaches everything it attached and returns what to
    /// tell its client, if it is still there.
    pub fn end_session(&self, session: &str) -> Vec<UsbMessage> {
        let mut registry = self.registry();
        let mut messages = registry.outbox.remove(session).unwrap_or_default();
        let version = registry.versions.remove(session).unwrap_or(1);
        registry.ahead.stream_ended(session);
        registry.attachments.retain_mut(|a| {
            // A device the driver kept already told its client; the console retries it.
            if a.session != session || matches!(a.stage, Stage::Stuck { .. }) {
                return true;
            }
            tracing::info!(client = %a.client, device = %a.device.name, "USB device detached: the stream ended");
            match a.ending.replace(Vec::new()) {
                Some(notice) => messages.extend(notice),
                None => messages.extend([
                    UsbMessage::Detach {
                        request_id: a.request_id,
                    },
                    status(a.request_id, UsbState::Detached, UsbReason::SessionEnd),
                ]),
            }
            if a.stage.is_waiting() {
                return false;
            }
            a.stopped.store(true, Ordering::Release);
            a.stop.notify_one();
            true
        });
        self.unlock_and_notify(registry);
        messages
            .into_iter()
            .filter_map(|message| message.for_version(version))
            .collect()
    }

    /// USB forwarding was turned off: ends every attachment now, as a console detach does,
    /// rather than when its stream ends. A device the driver kept stays for the console's
    /// retry. Returns how many it ended.
    pub fn disable(&self) -> usize {
        self.end_all(UsbReason::Disabled, |_| true)
    }

    /// Network adapters are no longer allowed: ends every attachment that is one or, still being
    /// opened, might turn out to be.
    pub fn disable_network_adapters(&self) -> usize {
        self.end_all(UsbReason::NetworkAdapter, |a| {
            a.network_adapters && (a.is_network || !matches!(a.stage, Stage::Attached { .. }))
        })
    }

    fn end_all(&self, reason: UsbReason, which: impl Fn(&Attachment) -> bool) -> usize {
        let mut registry = self.registry();
        let ending: Vec<_> = registry
            .attachments
            .iter()
            .filter(|a| !matches!(a.stage, Stage::Stuck { .. }) && which(a))
            .map(|a| (a.id, a.request_id))
            .collect();
        for &(id, request_id) in &ending {
            registry.end(
                id,
                vec![
                    UsbMessage::Detach { request_id },
                    status(request_id, UsbState::Detached, reason),
                ],
            );
        }
        if !ending.is_empty() {
            tracing::info!(
                devices = ending.len(),
                ?reason,
                "USB devices no longer allowed; detaching them"
            );
            self.mark_queued();
        }
        self.unlock_and_notify(registry);
        ending.len()
    }

    /// The console's list.
    pub fn list(&self) -> Vec<Listed> {
        self.registry()
            .attachments
            .iter()
            .map(|a| Listed {
                id: a.id,
                client: a.client.clone(),
                name: a.device.name.clone(),
                vid: a.device.vid,
                pid: a.device.pid,
                class: a.device.class,
                speed: a.device.speed,
                busid: a.device.busid.clone(),
                state: match (a.stage, a.ending.is_some()) {
                    (Stage::Stuck { .. }, _) => "detach_failed",
                    (_, true) => "detaching",
                    (Stage::Held, _) => "locked",
                    (Stage::Pending { .. }, _) => "waiting",
                    (Stage::Opening, _) => "opening",
                    (Stage::Attached { .. }, _) => "attached",
                },
                port: match a.stage {
                    Stage::Attached { port } => Some(port),
                    Stage::Stuck { port, .. } => port,
                    _ => None,
                },
                since_unix_ms: a
                    .since
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64),
                error: a.error.clone(),
            })
            .collect()
    }

    /// The console detaches attachment `id`; false when there is none. A device the driver
    /// kept is detached again here, blocking for usbip.exe; Err when the driver keeps it again.
    pub fn detach(&self, id: u64) -> Result<bool> {
        let mut registry = self.registry();
        let Some(index) = registry.index(id) else {
            return Ok(false);
        };
        let attachment = &registry.attachments[index];
        let request_id = attachment.request_id;
        if let Stage::Stuck { port, tcp_port } = attachment.stage {
            let busid = attachment.device.busid.clone();
            drop(registry);
            tracing::info!(id, "USB detach retried from the console");
            let unplugged = unplug(&*self.vhci(), port, tcp_port, &busid);
            let mut registry = self.registry();
            let Some(index) = registry.index(id) else {
                return Ok(true);
            };
            return match unplugged {
                Ok(()) => {
                    let attachment = registry.attachments.remove(index);
                    tracing::info!(client = %attachment.client, device = %attachment.device.name, "USB device detached from the console after a failed detach");
                    self.unlock_and_notify(registry);
                    Ok(true)
                }
                Err(error) => {
                    let error = error.context("the USB/IP driver still holds the device");
                    tracing::error!(id, error = format!("{error:#}"), "USB detach failed again");
                    registry.attachments[index].error = Some(format!("{error:#}"));
                    Err(error)
                }
            };
        }
        tracing::info!(id, "USB device detached from the console");
        let ended = registry.end(
            id,
            vec![
                UsbMessage::Detach { request_id },
                status(request_id, UsbState::Detached, UsbReason::None),
            ],
        );
        if ended {
            self.mark_queued();
        }
        self.unlock_and_notify(registry);
        Ok(ended)
    }

    /// Takes the tunnel token of the device with certificate `cert`.
    pub fn claim(
        &self,
        token: &[u8; TOKEN_BYTES],
        cert: &str,
        now: Instant,
    ) -> Result<Opened, Refused> {
        let mut registry = self.registry();
        let attachment = registry
            .attachments
            .iter_mut()
            .find(|a| same(&a.token, token) && a.cert == cert)
            .ok_or(Refused::Unknown)?;
        match attachment.stage {
            Stage::Pending { expires } if expires > now && attachment.ending.is_none() => {}
            Stage::Held | Stage::Pending { .. } => return Err(Refused::Unknown),
            Stage::Opening | Stage::Attached { .. } | Stage::Stuck { .. } => {
                return Err(Refused::Used);
            }
        }
        attachment.stage = Stage::Opening;
        Ok(Opened {
            id: attachment.id,
            request_id: attachment.request_id,
            device: attachment.device.clone(),
            network_adapters: attachment.network_adapters,
            client: attachment.client.clone(),
            stop: attachment.stop.clone(),
            stopped: attachment.stopped.clone(),
        })
    }

    /// The upgrade of a claimed tunnel failed.
    pub fn abandon(&self, opened: Opened, error: impl std::fmt::Display) {
        tracing::warn!(client = %opened.client, device = %opened.device.name, %error, "USB tunnel upgrade failed");
        self.finish(
            &opened,
            vec![status(
                opened.request_id,
                UsbState::Failed,
                UsbReason::DeviceError,
            )],
        );
    }

    /// The device's own description was read.
    fn described(&self, opened: &Opened, description: &description::Description) {
        let mut registry = self.registry();
        if let Some(index) = registry.index(opened.id) {
            let attachment = &mut registry.attachments[index];
            attachment.device.class = description.class;
            attachment.is_network = description.is_network;
        }
    }

    fn attached(&self, opened: &Opened, port: u32) {
        let mut registry = self.registry();
        let Some(index) = registry.index(opened.id) else {
            return;
        };
        let attachment = &mut registry.attachments[index];
        attachment.stage = Stage::Attached { port };
        if attachment.ending.is_none() {
            tracing::info!(client = %opened.client, device = %opened.device.name, port, "USB device attached");
            let session = attachment.session.clone();
            registry.queue(
                &session,
                [status(
                    opened.request_id,
                    UsbState::Attached,
                    UsbReason::None,
                )],
            );
            self.mark_queued();
        }
    }

    /// Forgets a relayed attachment and tells its client what ended it, unless that was said.
    fn finish(&self, opened: &Opened, natural: Vec<UsbMessage>) {
        let mut registry = self.registry();
        let Some(index) = registry.index(opened.id) else {
            return;
        };
        let attachment = registry.attachments.remove(index);
        let notice = attachment.ending.unwrap_or(natural);
        registry.queue(&attachment.session, notice);
        self.mark_queued();
        self.unlock_and_notify(registry);
    }

    /// The relay ended but the driver kept the device: the console keeps listing it until a
    /// retried detach works, and the client hears it failed instead of what ended it.
    fn stuck(
        &self,
        opened: &Opened,
        port: Option<u32>,
        tcp_port: u16,
        error: anyhow::Error,
        natural: Vec<UsbMessage>,
    ) {
        tracing::error!(client = %opened.client, device = %opened.device.name, ?port, error = format!("{error:#}"), "USB detach failed: the USB/IP driver still holds the device; detach it again in the console");
        let mut registry = self.registry();
        let Some(index) = registry.index(opened.id) else {
            return;
        };
        let attachment = &mut registry.attachments[index];
        attachment.stage = Stage::Stuck { port, tcp_port };
        attachment.error = Some(format!("{error:#}"));
        let notice: Vec<_> = attachment
            .ending
            .take()
            .unwrap_or(natural)
            .into_iter()
            .map(|message| match message {
                UsbMessage::Status { request_id, .. } => {
                    status(request_id, UsbState::Failed, UsbReason::Driver)
                }
                other => other,
            })
            .collect();
        let session = attachment.session.clone();
        registry.queue(&session, notice);
        self.mark_queued();
        self.unlock_and_notify(registry);
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
mod drain_tests {
    use super::*;
    use anyhow::bail;
    use std::sync::atomic::{AtomicBool, Ordering};
    use test_support::{FakeVhci, Script, client, rules};

    fn test_request(request_id: u32) -> UsbMessage {
        UsbMessage::AttachRequest {
            request_id,
            vid: 0x0781,
            pid: 0x5581,
            class: 8,
            speed: 3,
            busid: "1-1".into(),
            name: "Flash drive".into(),
        }
    }

    #[tokio::test]
    async fn wait_drained_returns_immediately_when_empty_and_wakes_when_pending_disables() {
        let forwarding = Arc::new(UsbForwarding::default());
        forwarding.set_vhci(test_support::installed());
        assert!(forwarding.wait_drained(Duration::from_millis(1)).await);

        forwarding.on_message("s1", &client(true), 2, rules(4), test_request(1));
        assert!(
            !forwarding.wait_drained(Duration::from_millis(20)).await,
            "pending attachment must block wait_drained until disabled"
        );

        let waiter = tokio::spawn({
            let forwarding = forwarding.clone();
            async move { forwarding.wait_drained(Duration::from_secs(5)).await }
        });
        tokio::task::yield_now().await;
        assert_eq!(forwarding.disable(), 1);
        assert!(waiter.await.unwrap());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn wait_drained_awaits_active_relay_detach_then_returns_true() {
        struct DelayedDetachVhci {
            inner: Arc<FakeVhci>,
            detached: AtomicBool,
        }
        impl Vhci for DelayedDetachVhci {
            fn locked(&self) -> bool {
                self.inner.locked()
            }
            fn installable(&self) -> bool {
                false
            }
            fn install(&self, _: &crate::state::Shared) -> Result<()> {
                bail!("not part of this test")
            }
            fn driver(&self) -> Driver {
                self.inner.driver()
            }
            fn is_driver(&self, peer: SocketAddr, relay: SocketAddr) -> Result<bool> {
                self.inner.is_driver(peer, relay)
            }
            fn attach(&self, tcp_port: u16, busid: &str) -> Result<u32> {
                self.inner.attach(tcp_port, busid)
            }
            fn detach(&self, port: u32, tcp_port: u16, busid: &str) -> Result<()> {
                std::thread::sleep(Duration::from_millis(80));
                self.detached.store(true, Ordering::Release);
                self.inner.detach(port, tcp_port, busid)
            }
            fn stop(&self, tcp_port: u16, busid: &str) -> Result<()> {
                self.inner.stop(tcp_port, busid)
            }
        }

        let (base_vhci, connections) = FakeVhci::scripted(true, Script::default());
        let vhci = Arc::new(DelayedDetachVhci {
            inner: base_vhci.clone(),
            detached: AtomicBool::new(false),
        });
        let forwarding = Arc::new(UsbForwarding::default());
        forwarding.set_vhci(vhci.clone());

        forwarding.on_message("s1", &client(true), 2, rules(4), test_request(7));
        let token = match forwarding.take("s1", Instant::now()).as_slice() {
            [UsbMessage::TunnelReady { token, .. }] => *token,
            other => panic!("unexpected messages: {other:?}"),
        };
        let opened = forwarding
            .claim(&token, "cert-phone", Instant::now())
            .unwrap();
        let (tunnel, mut client_end) = tokio::io::duplex(1 << 16);
        let served = tokio::spawn({
            let forwarding = forwarding.clone();
            async move { forwarding.serve(opened, tunnel, |_| ()).await }
        });

        tests::serve_flash_drive(&mut client_end).await;
        let _driver = connections.recv_timeout(Duration::from_secs(5)).unwrap();

        assert_eq!(forwarding.disable(), 1);
        assert!(forwarding.wait_drained(Duration::from_secs(5)).await);
        assert!(
            vhci.detached.load(Ordering::Acquire),
            "wait_drained must not return until usbip detach has completed"
        );
        served.await.unwrap();
    }

    #[tokio::test]
    async fn wait_drained_does_not_hang_on_stuck_entries() {
        let (vhci, _) = FakeVhci::scripted(
            true,
            Script {
                failed_detaches: 1,
                ..Script::default()
            },
        );
        let forwarding = Arc::new(UsbForwarding::default());
        forwarding.set_vhci(vhci);
        forwarding.on_message("s1", &client(true), 2, rules(4), test_request(9));
        let token = match forwarding.take("s1", Instant::now()).as_slice() {
            [UsbMessage::TunnelReady { token, .. }] => *token,
            other => panic!("unexpected messages: {other:?}"),
        };
        let opened = forwarding
            .claim(&token, "cert-phone", Instant::now())
            .unwrap();
        forwarding.stuck(&opened, Some(3), 12345, anyhow::anyhow!("busy"), vec![]);
        assert!(forwarding.wait_drained(Duration::from_millis(50)).await);
    }
}
