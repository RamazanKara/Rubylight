//! USB/IP loopback relay, and the checks on every transfer in flight.

use super::{
    Opened, Requested, UsbForwarding, Vhci,
    description::{self, Check, Description, NetworkAdapter},
    status, unplug,
};
use anyhow::{Context, Result, anyhow, bail};
use butterpollo_session::file_transfer::Pacer;
use rubylight_protocol::{
    usb::{UsbReason, UsbState},
    usbip::{self as wire, Header},
};
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex, atomic::Ordering},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Notify,
};

/// How long the client may take to import the device and answer for its descriptors.
const DESCRIBE_TIMEOUT: Duration = Duration::from_secs(20);
/// How long the driver may take to import the device.
const OPEN_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a stop while opening waits for an in-flight driver attach to finish after closing the
/// loopback listener, so we learn any hub port it allocated before unplugging.
const STOP_ATTACH_WAIT: Duration = Duration::from_secs(5);
/// How long the client waits at most to hear that its device is there while Windows still starts
/// it: the launch of its game waits for that too.
const START_TIMEOUT: Duration = Duration::from_secs(2);
/// How often the PC is asked whether it started the device.
const START_LOOK: Duration = Duration::from_millis(20);
/// Transfers in flight on one device; a driver keeps a few per endpoint.
const MAX_IN_FLIGHT: usize = 512;
/// Ceiling for relayed bytes, as the file-transfer pacer applies it: far above a
/// USB 2 device's bulk rate and a stream's share of the LAN, so only an unbounded
/// flood (a client answering submit after submit at loopback speed) is slowed.
const RELAY_RATE: u64 = 200 << 20;
/// What the relay may move at once after a pause, either direction.
const RELAY_BURST: u64 = 8 << 20;
/// How long a client may leave the driver without an answer it owes at once before
/// its relay is closed: a dead client must not hold the hub port and device slot to
/// the session's end. A device at rest owes none ([`InFlight::awaits_answer`]).
const IDLE_TIMEOUT: Duration = Duration::from_secs(600);
/// How often the idle watch checks the last activity.
const IDLE_CHECK: Duration = Duration::from_secs(30);

/// [`unplug`] off the async workers: usbip.exe takes up to 15 s.
async fn unplug_blocking(
    vhci: Arc<dyn Vhci>,
    port: Option<u32>,
    tcp_port: u16,
    busid: String,
) -> Result<()> {
    tokio::task::spawn_blocking(move || unplug(&*vhci, port, tcp_port, &busid))
        .await
        .context("the driver's detach stopped")?
}

/// Returns once programs on this PC can use the device the driver took in, or after
/// [`START_TIMEOUT`]. The PC reads the device to start it, so the relay has to run meanwhile.
async fn started(vhci: Arc<dyn Vhci>, device: &Requested) {
    let (vid, pid) = (device.vid, device.pid);
    let looks = async {
        loop {
            let vhci = vhci.clone();
            let look = tokio::task::spawn_blocking(move || vhci.started(vid, pid));
            if look.await.unwrap_or(true) {
                return;
            }
            tokio::time::sleep(START_LOOK).await;
        }
    };
    if tokio::time::timeout(START_TIMEOUT, looks).await.is_err() {
        tracing::warn!(device = %device.name, "this PC has not started the USB device yet");
    }
}

impl UsbForwarding {
    /// Relays a claimed tunnel to the driver until either end closes or something detaches it.
    /// `attached` hears of the device once it is on this PC.
    pub async fn serve<T>(&self, opened: Opened, mut tunnel: T, attached: impl FnOnce(&Attached))
    where
        T: AsyncRead + AsyncWrite + Unpin + Send,
    {
        struct RelayGuard<'a> {
            forwarding: &'a UsbForwarding,
            id: u64,
            settled: bool,
        }
        impl Drop for RelayGuard<'_> {
            fn drop(&mut self) {
                if !self.settled {
                    self.forwarding.cancel_unsettled(self.id);
                }
            }
        }
        let mut guard = RelayGuard {
            forwarding: self,
            id: opened.id,
            settled: false,
        };
        let vhci = self.vhci();
        let busid = opened.device.busid.clone();
        let check = Check::new(&opened.device, opened.network_adapters);
        let outcome = match self.describe(&vhci, &mut tunnel, &opened, check).await {
            Ok(Some(description)) => open(vhci.clone(), &opened, description.import).await,
            Ok(None) => Ok(OpenOutcome::Stopped {
                tcp_port: None,
                port: None,
            }),
            Err(failed) => Err(failed),
        };
        let (mut driver, tcp_port, port) = match outcome {
            Ok(OpenOutcome::Opened {
                driver,
                tcp_port,
                port,
            }) => (driver, tcp_port, port),
            Ok(OpenOutcome::Stopped { tcp_port, port }) => {
                if let Some(tcp_port) = tcp_port
                    && let Err(error) = unplug_blocking(vhci, port, tcp_port, busid).await
                {
                    guard.settled = true;
                    return self.stuck(&opened, port, tcp_port, error, Vec::new());
                }
                guard.settled = true;
                return self.finish(&opened, Vec::new());
            }
            Err(mut failed) => {
                if failed.reason == UsbReason::Driver && vhci.restart_may_help() {
                    failed.reason = UsbReason::Restart;
                }
                tracing::warn!(client = %opened.client, device = %opened.device.name, error = format!("{:#}", failed.error), reason = ?failed.reason, "USB attach failed");
                let notice = vec![failed.notice(opened.request_id)];
                // Whatever the driver took in comes out again.
                if let Some(tcp_port) = failed.tcp_port
                    && let Err(error) = unplug_blocking(vhci, failed.port, tcp_port, busid).await
                {
                    guard.settled = true;
                    return self.stuck(&opened, failed.port, tcp_port, error, notice);
                }
                guard.settled = true;
                return self.finish(&opened, notice);
            }
        };
        let outcome = {
            let mut pump = std::pin::pin!(pump(&mut driver, tunnel, &opened.stop, check));
            tokio::select! {
                outcome = &mut pump => outcome,
                () = started(vhci.clone(), &opened.device) => {
                    self.attached(&opened, port);
                    attached(&Attached {
                        vid: opened.device.vid,
                        pid: opened.device.pid,
                        name: &opened.device.name,
                    });
                    pump.await
                }
            }
        };
        // The driver's connection stays open until it detached: closing it first would have
        // the driver drop the device on its own and the detach find no port.
        let mut held = Some(port);
        let mut detached = unplug_blocking(vhci.clone(), held, tcp_port, busid.clone()).await;
        drop(driver);
        if let Err(error) = &detached
            && matches!(outcome, Ok(Closed::Driver))
        {
            // A driver that closed its end has unplugged the device itself: its port is gone.
            tracing::warn!(
                port,
                error = format!("{error:#}"),
                "USB detach found no port after the driver closed the relay"
            );
            held = None;
            detached = unplug_blocking(vhci, held, tcp_port, busid).await;
        }
        if let Err(error) = detached {
            let natural = vec![status(
                opened.request_id,
                UsbState::Failed,
                UsbReason::Driver,
            )];
            guard.settled = true;
            return self.stuck(&opened, held, tcp_port, error, natural);
        }
        let natural = match outcome {
            Ok(Closed::Requested) => Vec::new(),
            Ok(Closed::Device) => {
                tracing::info!(client = %opened.client, device = %opened.device.name, "USB device detached: the client closed its tunnel");
                vec![status(
                    opened.request_id,
                    UsbState::Detached,
                    UsbReason::None,
                )]
            }
            Ok(Closed::Driver) => {
                tracing::warn!(client = %opened.client, device = %opened.device.name, "USB device detached: the driver closed it");
                vec![status(
                    opened.request_id,
                    UsbState::Failed,
                    UsbReason::Driver,
                )]
            }
            Ok(Closed::Idle) => {
                tracing::warn!(client = %opened.client, device = %opened.device.name, "USB device detached: the relay timed out idle");
                vec![status(
                    opened.request_id,
                    UsbState::Failed,
                    UsbReason::DeviceError,
                )]
            }
            Err(error) => {
                tracing::warn!(client = %opened.client, device = %opened.device.name, error = format!("{error:#}"), "USB device detached: the relay failed");
                let reason = if error.is::<NetworkAdapter>() {
                    UsbReason::NetworkAdapter
                } else {
                    UsbReason::DeviceError
                };
                vec![status(opened.request_id, UsbState::Failed, reason)]
            }
        };
        guard.settled = true;
        self.finish(&opened, natural);
    }

    /// Reads what the device says about itself before the driver hears of it. None when something
    /// detached it meanwhile.
    async fn describe<T>(
        &self,
        vhci: &Arc<dyn Vhci>,
        tunnel: &mut T,
        opened: &Opened,
        check: Check,
    ) -> Result<Option<Description>, OpenFailed>
    where
        T: AsyncRead + AsyncWrite + Unpin,
    {
        let failed = |reason, error| OpenFailed {
            reason,
            error,
            tcp_port: None,
            port: None,
        };
        let pc = vhci.clone();
        // It may have been locked since the client got its token.
        if tokio::task::spawn_blocking(move || pc.locked())
            .await
            .unwrap_or(true)
        {
            return Err(failed(UsbReason::Locked, anyhow!("the PC is locked")));
        }
        if opened.stopped.load(Ordering::Acquire) {
            return Ok(None);
        }
        let read = tokio::time::timeout(
            DESCRIBE_TIMEOUT,
            description::read(tunnel, &opened.device, check),
        );
        let description = tokio::select! {
            () = opened.stop.notified() => return Ok(None),
            read = read => read
                .unwrap_or_else(|_| Err(anyhow!("no answer within {DESCRIBE_TIMEOUT:?}")))
                .context("reading the device's own description"),
        };
        match description {
            Ok(description) => {
                self.described(opened, &description);
                Ok(Some(description))
            }
            Err(error) if error.is::<NetworkAdapter>() => {
                Err(failed(UsbReason::NetworkAdapter, error))
            }
            Err(error) => Err(failed(UsbReason::DeviceError, error)),
        }
    }
}

/// A device that is on this PC now.
pub struct Attached<'a> {
    pub vid: u16,
    pub pid: u16,
    /// As the client calls it.
    pub name: &'a str,
}

/// Why a device did not attach, and what the driver may still hold.
struct OpenFailed {
    reason: UsbReason,
    error: anyhow::Error,
    /// The relay's port once the driver was asked to attach.
    tcp_port: Option<u16>,
    /// The hub port, when the driver reported one.
    port: Option<u32>,
}
impl OpenFailed {
    fn notice(&self, request_id: u32) -> rubylight_protocol::usb::UsbMessage {
        // What this PC does not take was refused; anything else went wrong.
        let state = match self.reason {
            UsbReason::Locked | UsbReason::NetworkAdapter => UsbState::Refused,
            _ => UsbState::Failed,
        };
        status(request_id, state, self.reason)
    }
}

enum OpenOutcome {
    Opened {
        driver: TcpStream,
        tcp_port: u16,
        port: u32,
    },
    Stopped {
        /// `None` when stop arrived before the loopback listener / `vhci.attach` started.
        tcp_port: Option<u16>,
        port: Option<u32>,
    },
}

/// Imports the device into the driver: the driver connects and gets `reply`, the client's answer,
/// while it attaches. Returns the driver's connection, the loopback port and the hub port.
async fn open(
    vhci: Arc<dyn Vhci>,
    opened: &Opened,
    reply: Vec<u8>,
) -> Result<OpenOutcome, OpenFailed> {
    if opened.stopped.load(Ordering::Acquire) {
        return Ok(OpenOutcome::Stopped {
            tcp_port: None,
            port: None,
        });
    }
    let unbound = |error: anyhow::Error| OpenFailed {
        reason: UsbReason::Driver,
        error,
        tcp_port: None,
        port: None,
    };
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .context("binding the USB/IP relay")
        .map_err(unbound)?;
    let relay = listener
        .local_addr()
        .context("the USB/IP relay's port")
        .map_err(unbound)?;
    let tcp_port = relay.port();
    let busid = opened.device.busid.clone();
    let attaching = vhci.clone();
    // Spawn eagerly so `attach` is never lazily started after `listener` has already dropped.
    let mut attach = tokio::task::spawn_blocking(move || attaching.attach(tcp_port, &busid));
    let mut stopped = false;
    let (imported, mut attached) = {
        let mut import = std::pin::pin!(tokio::time::timeout(
            OPEN_TIMEOUT,
            import(vhci, listener, relay, &opened.device, &reply)
        ));
        let (mut imported, mut attached) = (None, None);
        while imported.is_none() || attached.is_none() {
            if opened.stopped.load(Ordering::Acquire) {
                stopped = true;
                break;
            }
            tokio::select! {
                () = opened.stop.notified() => {
                    stopped = true;
                    break;
                }
                result = &mut import, if imported.is_none() => {
                    let outcome = result.unwrap_or_else(|_| {
                        Err(anyhow!("the driver did not import the device within {OPEN_TIMEOUT:?}"))
                    });
                    let failed = outcome.is_err();
                    imported = Some(outcome);
                    if failed {
                        // Drop `import` (and its loopback listener / accepted driver socket)
                        // immediately so an in-flight `vhci.attach()` sees EOF and unblocks.
                        break;
                    }
                }
                result = &mut attach, if attached.is_none() => {
                    let result = result
                        .context("the driver's attach stopped")
                        .and_then(|inner| inner);
                    // A failed attach never imports: stop waiting for it.
                    if result.is_err() && imported.is_none() {
                        imported = Some(Err(anyhow!("the driver did not import the device")));
                    }
                    attached = Some(result);
                }
            }
        }
        (imported, attached)
    };
    if stopped {
        // `import` (and its loopback listener) has been dropped above; drop any accepted driver
        // socket too so an in-flight `vhci.attach()` unblocks and reports any allocated hub port.
        drop(imported);
        if attached.is_none() {
            attached = tokio::time::timeout(STOP_ATTACH_WAIT, &mut attach)
                .await
                .ok()
                .map(|r| {
                    r.context("the driver's attach stopped")
                        .and_then(|inner| inner)
                });
        }
        let port = attached.and_then(Result::ok);
        return Ok(OpenOutcome::Stopped {
            tcp_port: Some(tcp_port),
            port,
        });
    }
    if attached.is_none() {
        // `import` failed or timed out and broke out early; `listener` and any accepted socket
        // are already dropped. Give `attach` a bounded window to report its allocated hub port
        // before handing off to `unplug_blocking`.
        attached = tokio::time::timeout(STOP_ATTACH_WAIT, &mut attach)
            .await
            .ok()
            .map(|r| {
                r.context("the driver's attach stopped")
                    .and_then(|inner| inner)
            })
            .or_else(|| Some(Err(anyhow!("the driver's attach did not finish in time"))));
    }
    let (imported, attached) = (imported.unwrap(), attached.unwrap());
    // The caller unplugs whatever the driver may hold once the attach started.
    let failed = |error, port| OpenFailed {
        reason: UsbReason::Driver,
        error,
        tcp_port: Some(tcp_port),
        port,
    };
    match (imported, attached) {
        (Ok(driver), Ok(port)) => Ok(OpenOutcome::Opened {
            driver,
            tcp_port,
            port,
        }),
        (Err(error), Ok(port)) => Err(failed(error, Some(port))),
        (Ok(driver), Err(error)) => {
            // Without its connection the driver lets go of a device it plugged in anyway.
            drop(driver);
            Err(failed(error, None))
        }
        (Err(_), Err(error)) => Err(failed(error, None)),
    }
}

/// Takes the driver's connection and answers its import request with `reply`, the client's own.
/// Connections from anyone but the driver are dropped; the caller's deadline bounds the wait.
async fn import(
    vhci: Arc<dyn Vhci>,
    listener: TcpListener,
    relay: SocketAddr,
    device: &Requested,
    reply: &[u8],
) -> Result<TcpStream> {
    let mut driver = loop {
        let (stream, peer) = listener.accept().await.context("accepting the driver")?;
        let checking = vhci.clone();
        let known = tokio::task::spawn_blocking(move || checking.is_driver(peer, relay))
            .await
            .context("the driver check stopped")
            .and_then(|known| known)
            .context("checking who connected to the USB/IP relay")?;
        if known {
            break stream;
        }
        tracing::error!(%peer, device = %device.name, "dropped a connection to the USB/IP relay that was not the driver's");
    };
    drop(listener);
    let _ = driver.set_nodelay(true);
    let mut request = [0; wire::IMPORT_REQUEST_BYTES];
    driver
        .read_exact(&mut request)
        .await
        .context("reading the driver's import request")?;
    let asked = wire::decode_import_request(&request);
    if asked.as_deref() != Some(&device.busid) {
        bail!("the driver asked for {asked:?}, not {}", device.busid);
    }
    driver
        .write_all(reply)
        .await
        .context("answering the driver's import request")?;
    Ok(driver)
}

/// Which end closed a relay cleanly.
#[derive(Debug, PartialEq, Eq)]
enum Closed {
    Requested,
    Device,
    Driver,
    Idle,
}

struct Submitted {
    direction: u32,
    ep: u32,
    length: u32,
    packets: u32,
    setup: [u8; 8],
    /// The isochronous packets the driver asked for; the reply must keep their layout.
    iso: Box<[wire::IsoPacket]>,
}

/// The driver's transfers the client has yet to answer.
#[derive(Default)]
struct InFlight {
    submits: std::collections::HashMap<u32, Submitted>,
    /// Unlink seqnum to the submit it cancels.
    unlinks: std::collections::HashMap<u32, u32>,
}
impl InFlight {
    /// Whether the driver waits for something a live device answers at once: a control or
    /// OUT transfer, or an unlink. An IN transfer waits until the device has something to
    /// say: a flight stick at rest, a security key or a serial adapter may be quiet for hours.
    fn awaits_answer(&self) -> bool {
        !self.unlinks.is_empty()
            || self
                .submits
                .values()
                .any(|s| s.ep == 0 || s.direction == wire::DIR_OUT)
    }
}

/// Passes USB/IP both ways until an end closes or `stop` is notified. The driver's connection
/// stays open for the detach.
async fn pump<T>(driver: &mut TcpStream, tunnel: T, stop: &Notify, check: Check) -> Result<Closed>
where
    T: AsyncRead + AsyncWrite + Unpin,
{
    let (mut from_driver, mut to_driver) = driver.split();
    let (mut from_client, mut to_client) = tokio::io::split(tunnel);
    let flight = Mutex::new(InFlight::default());
    let activity = Mutex::new(Instant::now());
    let mut client_pacer = Pacer::new(Some(RELAY_RATE), RELAY_BURST, Instant::now());
    let mut driver_pacer = Pacer::new(Some(RELAY_RATE), RELAY_BURST, Instant::now());
    tokio::select! {
        result = commands(&mut from_driver, &mut to_client, &flight, &mut client_pacer, &activity) => result.map(|()| Closed::Driver),
        result = replies(&mut from_client, &mut to_driver, &flight, &mut driver_pacer, &activity, check) => result.map(|()| Closed::Device),
        () = stop.notified() => Ok(Closed::Requested),
        () = idle_for(&activity, &flight, IDLE_TIMEOUT, IDLE_CHECK) => Ok(Closed::Idle),
    }
}

/// Resolves once the client has owed the driver an answer for `limit` while neither
/// direction moved, looking every `check`.
async fn idle_for(
    activity: &Mutex<Instant>,
    flight: &Mutex<InFlight>,
    limit: Duration,
    check: Duration,
) {
    loop {
        tokio::time::sleep(check).await;
        if !flight.lock().unwrap().awaits_answer() {
            // At rest: the wait for the next answer starts anew.
            touch_activity(activity);
            continue;
        }
        let idle = activity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .elapsed();
        if idle >= limit {
            return;
        }
    }
}

/// Notes relay traffic in either direction for [`idle_for`].
fn touch_activity(activity: &Mutex<Instant>) {
    *activity
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Instant::now();
}

/// Waits until the pacer allows `bytes` through, as file transfers wait.
async fn pace(pacer: &mut Pacer, bytes: u64) {
    let wait = pacer.take(bytes, Instant::now());
    if !wait.is_zero() {
        tokio::time::sleep(wait).await;
    }
}

/// Reads one header; false when the peer closed between messages.
async fn header<R: AsyncRead + Unpin>(
    from: &mut R,
    header: &mut [u8; wire::HEADER_BYTES],
) -> Result<bool> {
    let first = from.read(header).await?;
    if first == 0 {
        return Ok(false);
    }
    from.read_exact(&mut header[first..]).await?;
    Ok(true)
}

/// The driver's submits and unlinks, to the client.
async fn commands<R, W>(
    from: &mut R,
    to: &mut W,
    flight: &Mutex<InFlight>,
    pacer: &mut Pacer,
    activity: &Mutex<Instant>,
) -> Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut message = Vec::new();
    loop {
        let mut head = [0; wire::HEADER_BYTES];
        if !header(from, &mut head)
            .await
            .context("reading the driver")?
        {
            return Ok(());
        }
        let header = match Header::decode(&head) {
            Some(header @ (Header::Submit { .. } | Header::Unlink { .. })) => header,
            other => bail!("the driver sent {other:?}"),
        };
        let payload = match header {
            Header::Submit {
                base,
                length,
                packets,
                ..
            } => wire::submit_payload(base.direction, length, packets).with_context(|| {
                format!("the driver submitted {length} bytes, {packets} packets")
            })?,
            _ => 0,
        };
        message.clear();
        message.extend_from_slice(&head);
        message.resize(wire::HEADER_BYTES + payload, 0);
        from.read_exact(&mut message[wire::HEADER_BYTES..])
            .await
            .context("reading the driver")?;
        // In flight before the client can see it, so its reply finds it.
        match header {
            Header::Submit {
                base,
                length,
                packets,
                setup,
                ..
            } => {
                let mut flight = flight.lock().unwrap();
                if flight.submits.len() >= MAX_IN_FLIGHT {
                    bail!("the driver has more than {MAX_IN_FLIGHT} transfers in flight");
                }
                let submitted = Submitted {
                    direction: base.direction,
                    ep: base.ep,
                    length,
                    packets,
                    setup,
                    iso: wire::iso_descriptors(&message[wire::HEADER_BYTES..], packets)
                        .context("the driver's packet descriptors")?
                        .collect(),
                };
                if flight.submits.insert(base.seqnum, submitted).is_some() {
                    bail!("the driver reused seqnum {}", base.seqnum);
                }
            }
            Header::Unlink { base, unlink } => {
                let mut flight = flight.lock().unwrap();
                if flight.unlinks.len() >= MAX_IN_FLIGHT {
                    bail!("the driver has more than {MAX_IN_FLIGHT} unlinks in flight");
                }
                if flight.unlinks.insert(base.seqnum, unlink).is_some() {
                    bail!("the driver reused unlink seqnum {}", base.seqnum);
                }
            }
            _ => {}
        }
        pace(pacer, message.len() as u64).await;
        to.write_all(&message).await.context("writing the tunnel")?;
        to.flush().await.context("writing the tunnel")?;
        touch_activity(activity);
    }
}

/// The client's replies, to the driver, each checked against what the driver asked.
async fn replies<R, W>(
    from: &mut R,
    to: &mut W,
    flight: &Mutex<InFlight>,
    pacer: &mut Pacer,
    activity: &Mutex<Instant>,
    check: Check,
) -> Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut message = Vec::new();
    loop {
        let mut head = [0; wire::HEADER_BYTES];
        if !header(from, &mut head)
            .await
            .context("reading the tunnel")?
        {
            return Ok(());
        }
        let mut answered = None;
        let payload = match Header::decode(&head) {
            Some(Header::RetSubmit {
                base,
                length,
                packets,
                ..
            }) => {
                let submitted = flight
                    .lock()
                    .unwrap()
                    .submits
                    .remove(&base.seqnum)
                    .with_context(|| {
                        format!(
                            "the client answered seqnum {}, which is not in flight",
                            base.seqnum
                        )
                    })?;
                let payload = wire::reply_payload(
                    submitted.direction,
                    submitted.length,
                    submitted.packets,
                    length,
                    packets,
                )
                .with_context(|| {
                    format!(
                        "the client answered {} bytes and {packets} packets to {} bytes and {} packets",
                        length, submitted.length, submitted.packets
                    )
                })?;
                answered = Some((base.seqnum, length, submitted));
                payload
            }
            Some(Header::RetUnlink { base, .. }) => {
                let mut flight = flight.lock().unwrap();
                let unlinked = flight.unlinks.remove(&base.seqnum).with_context(|| {
                    format!(
                        "the client answered unlink {}, which is not in flight",
                        base.seqnum
                    )
                })?;
                // Whatever the status (-ECONNRESET when it cancelled the transfer, 0 or -ENOENT
                // when the transfer had finished, -ESHUTDOWN when the device went away), no
                // RET_SUBMIT follows: one that came first already took it out.
                flight.submits.remove(&unlinked);
                0
            }
            other => bail!("the client sent {other:?}"),
        };
        message.clear();
        message.extend_from_slice(&head);
        message.resize(wire::HEADER_BYTES + payload, 0);
        from.read_exact(&mut message[wire::HEADER_BYTES..])
            .await
            .context("reading the tunnel")?;
        // What the device says about itself must stay what was read before it was attached.
        if let Some((_, _, submitted)) = &answered
            && submitted.ep == 0
            && submitted.direction == wire::DIR_IN
        {
            check.answer(&submitted.setup, &message[wire::HEADER_BYTES..])?;
        }
        // The driver places isochronous data by the descriptors, so they must describe it.
        if let Some((seqnum, length, submitted)) = answered
            && !submitted.iso.is_empty()
        {
            let replied = wire::iso_descriptors(&message[wire::HEADER_BYTES..], submitted.packets)
                .context("the client's packet descriptors")?;
            if !wire::iso_reply_fits(&submitted.iso, replied, length) {
                bail!(
                    "the client's isochronous packets for seqnum {seqnum} do not match the {} bytes it answered or the packets asked for",
                    length
                );
            }
        }
        pace(pacer, message.len() as u64).await;
        to.write_all(&message).await.context("writing the driver")?;
        touch_activity(activity);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether the relay is closed as idle well past the limit with `submits` (endpoint and
    /// direction) and `unlinks` unanswered.
    async fn closes(submits: &[(u32, u32)], unlinks: usize) -> bool {
        let flight = Mutex::new(InFlight::default());
        {
            let mut flight = flight.lock().unwrap();
            for (seqnum, &(ep, direction)) in (1..).zip(submits) {
                let submitted = Submitted {
                    direction,
                    ep,
                    length: 64,
                    packets: 0,
                    setup: [0; 8],
                    iso: Box::default(),
                };
                flight.submits.insert(seqnum, submitted);
            }
            flight.unlinks.extend((100..).zip(1..).take(unlinks));
        }
        let activity = Mutex::new(Instant::now());
        let limit = Duration::from_millis(20);
        let idle = idle_for(&activity, &flight, limit, Duration::from_millis(5));
        tokio::time::timeout(Duration::from_millis(500), idle)
            .await
            .is_ok()
    }

    /// A stick at rest, a security key or an idle flash drive moves nothing for as long as
    /// nobody uses it; it stayed attached for ten minutes only.
    #[tokio::test]
    async fn a_quiet_device_stays_attached_and_a_client_that_owes_an_answer_does_not() {
        assert!(!closes(&[], 0).await, "nothing in flight");
        assert!(
            !closes(&[(1, wire::DIR_IN), (3, wire::DIR_IN)], 0).await,
            "reports the device has yet to send"
        );
        assert!(closes(&[(0, wire::DIR_IN)], 0).await, "a control request");
        assert!(closes(&[(2, wire::DIR_OUT)], 0).await, "an OUT transfer");
        assert!(closes(&[(1, wire::DIR_IN)], 1).await, "an unlink");
    }
}
