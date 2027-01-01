//! Test-harness fake VHCI driver for USB/IP forwarding tests.
use super::{Rules, Vhci, wire};
use anyhow::{Context, Result, bail};
use butterpollo_session::usbip_doctor::{DevnodeProbe, Driver, ServiceProbe, UsbipProbe, diagnose};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// How a [`FakeVhci`] misbehaves.
#[derive(Default)]
pub(crate) struct Script {
    /// Another process reaches the relay before the driver does.
    pub(crate) stranger: bool,
    /// usbip.exe fails after the driver imported the device.
    pub(crate) attach_fails: bool,
    /// Detaches that fail before one works.
    pub(crate) failed_detaches: usize,
    /// Whether the driver's connection is still open when it detaches.
    pub(crate) watch_driver: bool,
    /// Optional delay inside `attach` after the import exchange completes.
    pub(crate) attach_finish_delay: Option<Duration>,
}

pub fn client(allow_usb: bool) -> butterpollo_session::state::Client {
    let mut extra = std::collections::BTreeMap::new();
    if allow_usb {
        extra.insert("allow_usb".to_owned(), serde_json::Value::Bool(true));
    }
    butterpollo_session::state::Client {
        name: "phone".into(),
        cert: "cert-phone".into(),
        uuid: "uuid-phone".into(),
        perm: 0,
        enabled: true,
        extra,
    }
}

/// The rules of a host that takes `limit` USB devices, for a client that may.
pub fn rules(limit: u8) -> Rules {
    Rules {
        enabled: true,
        permitted: true,
        limit,
        network_adapters: false,
    }
}

/// What the doctor finds on a PC whose driver works.
pub fn working_driver() -> UsbipProbe {
    UsbipProbe {
        client_exe_present: true,
        ude_service: ServiceProbe {
            present: true,
            running: true,
            ..Default::default()
        },
        vhci_devnodes: vec![DevnodeProbe {
            hardware_id: r"ROOT\USBIP_WIN2\UDE".into(),
            problem_code: 0,
            started: true,
        }],
        ..no_driver()
    }
}
/// On one without a driver.
pub fn no_driver() -> UsbipProbe {
    UsbipProbe {
        installer_bundle_present: true,
        ..Default::default()
    }
}
/// What an installer leaves behind that failed halfway: its program is there, the driver is not.
pub fn broken_driver() -> UsbipProbe {
    UsbipProbe {
        client_exe_present: true,
        ..no_driver()
    }
}

/// How an installation ends: what the doctor finds then, and whether the installer itself failed.
pub type Installation = (UsbipProbe, Result<()>);

/// A driver that imports the device like usbip-win2 does and hands its connection to the test.
pub struct FakeVhci {
    /// What the doctor finds. An installation leaves its own here.
    pub found: Mutex<UsbipProbe>,
    /// Whether the PC is locked.
    pub locked: AtomicBool,
    /// Whether the PC still reads the device it took in, before programs can use it.
    pub starting: AtomicBool,
    /// What happens once while the PC is asked whether it is locked.
    pub(crate) while_asked: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Whether the driver runs since its first installation without a restart of the PC.
    pub restart_may_help: AtomicBool,
    /// Whether Rubylight could install the driver on this PC.
    pub installable: AtomicBool,
    /// How an installation ends. It waits for the answer; without one here nothing may be
    /// installed.
    pub installs: Mutex<Option<mpsc::Receiver<Installation>>>,
    script: Script,
    /// How often the install check ran.
    pub(crate) checks: AtomicUsize,
    connections: Mutex<mpsc::Sender<std::net::TcpStream>>,
    /// Local ports of the driver's connections and of a stranger's, and the ones turned away.
    pub(crate) drivers: Mutex<Vec<u16>>,
    strangers: Mutex<Vec<u16>>,
    pub(crate) rejected: Mutex<Vec<u16>>,
    pub(crate) stranger: Mutex<Option<std::net::TcpStream>>,
    watched: Mutex<Option<std::net::TcpStream>>,
    pub(crate) open_at_detach: Mutex<Vec<bool>>,
    failed_detaches: AtomicUsize,
    detached: Mutex<Vec<(u32, String)>>,
    stopped: Mutex<Vec<String>>,
}
impl FakeVhci {
    pub fn new(ready: bool) -> (Arc<Self>, mpsc::Receiver<std::net::TcpStream>) {
        Self::scripted(ready, Script::default())
    }
    pub(crate) fn scripted(
        ready: bool,
        script: Script,
    ) -> (Arc<Self>, mpsc::Receiver<std::net::TcpStream>) {
        let (sender, receiver) = mpsc::channel();
        let vhci = Arc::new(Self {
            found: Mutex::new(if ready { working_driver() } else { no_driver() }),
            locked: AtomicBool::new(false),
            starting: AtomicBool::new(false),
            while_asked: Mutex::default(),
            restart_may_help: AtomicBool::new(false),
            installable: AtomicBool::new(true),
            installs: Mutex::default(),
            failed_detaches: AtomicUsize::new(script.failed_detaches),
            script,
            checks: AtomicUsize::default(),
            connections: Mutex::new(sender),
            drivers: Mutex::default(),
            strangers: Mutex::default(),
            rejected: Mutex::default(),
            stranger: Mutex::default(),
            watched: Mutex::default(),
            open_at_detach: Mutex::default(),
            detached: Mutex::default(),
            stopped: Mutex::default(),
        });
        (vhci, receiver)
    }
    pub fn detached(&self) -> Vec<(u32, String)> {
        self.detached.lock().unwrap().clone()
    }
    #[cfg(test)]
    pub(crate) fn stopped(&self) -> Vec<String> {
        self.stopped.lock().unwrap().clone()
    }
    /// Waits up to 5 s for `done`.
    fn wait(what: &str, mut done: impl FnMut() -> bool) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            if Instant::now() >= deadline {
                bail!("timed out waiting for {what}");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }
}
impl Vhci for FakeVhci {
    fn installable(&self) -> bool {
        self.installable.load(Ordering::Relaxed)
    }
    fn install(&self, _: &crate::state::Shared) -> Result<()> {
        let installs = self.installs.lock().unwrap().take();
        let (found, installer) = installs
            .context("nothing may be installed here")?
            .recv_timeout(Duration::from_secs(5))?;
        *self.found.lock().unwrap() = found.clone();
        installer?;
        crate::usb_doctor::verdict(&diagnose(&found))
    }
    fn locked(&self) -> bool {
        let meanwhile = self.while_asked.lock().unwrap().take();
        if let Some(meanwhile) = meanwhile {
            meanwhile();
        }
        self.locked.load(Ordering::Relaxed)
    }
    fn started(&self, _: u16, _: u16) -> bool {
        !self.starting.load(Ordering::Relaxed)
    }
    fn driver(&self) -> Driver {
        self.checks.fetch_add(1, Ordering::Relaxed);
        diagnose(&self.found.lock().unwrap()).driver()
    }
    fn restart_may_help(&self) -> bool {
        self.restart_may_help.load(Ordering::Relaxed)
    }
    fn is_driver(&self, peer: SocketAddr, relay: SocketAddr) -> Result<bool> {
        assert!(relay.ip().is_loopback());
        let mut known = None;
        Self::wait("a known peer", || {
            let port = peer.port();
            if self.drivers.lock().unwrap().contains(&port) {
                known = Some(true);
            } else if self.strangers.lock().unwrap().contains(&port) {
                self.rejected.lock().unwrap().push(port);
                known = Some(false);
            }
            known.is_some()
        })?;
        Ok(known == Some(true))
    }
    fn attach(&self, tcp_port: u16, busid: &str) -> Result<u32> {
        if self.script.stranger {
            let stranger = std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, tcp_port))?;
            let port = stranger.local_addr()?.port();
            self.strangers.lock().unwrap().push(port);
            *self.stranger.lock().unwrap() = Some(stranger);
            // The driver connects once the relay turned the stranger away.
            Self::wait("the stranger's rejection", || {
                self.rejected.lock().unwrap().contains(&port)
            })?;
        }
        let mut driver = std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, tcp_port))?;
        self.drivers
            .lock()
            .unwrap()
            .push(driver.local_addr()?.port());
        driver.write_all(&wire::import_request(busid).context("busid")?)?;
        let mut head = [0; wire::OP_HEADER_BYTES];
        driver.read_exact(&mut head)?;
        let header = wire::OpHeader::decode(&head);
        if header.status != 0 {
            bail!("import refused: {}", header.status);
        }
        let mut device = [0; wire::DEVICE_BYTES];
        driver.read_exact(&mut device)?;
        if self.script.watch_driver {
            *self.watched.lock().unwrap() = Some(driver.try_clone()?);
        }
        self.connections.lock().unwrap().send(driver)?;
        if self.script.attach_fails {
            bail!("usbip.exe attach did not finish");
        }
        if let Some(delay) = self.script.attach_finish_delay {
            std::thread::sleep(delay);
        }
        Ok(3)
    }
    fn detach(&self, port: u32, _tcp_port: u16, busid: &str) -> Result<()> {
        if let Some(watched) = &*self.watched.lock().unwrap() {
            watched.set_nonblocking(true)?;
            let open = match watched.peek(&mut [0]) {
                Ok(read) => read > 0,
                Err(error) => error.kind() == std::io::ErrorKind::WouldBlock,
            };
            self.open_at_detach.lock().unwrap().push(open);
        }
        self.detached.lock().unwrap().push((port, busid.to_owned()));
        if self
            .failed_detaches
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                left.checked_sub(1)
            })
            .is_ok()
        {
            bail!("usbip.exe detach --port {port} failed");
        }
        Ok(())
    }
    fn stop(&self, _tcp_port: u16, busid: &str) -> Result<()> {
        self.stopped.lock().unwrap().push(busid.to_owned());
        Ok(())
    }
}

/// An installed driver for tests that never attach.
pub fn installed() -> Arc<dyn Vhci> {
    FakeVhci::new(true).0
}
