//! The command line, the private data folder, PINs typed in the terminal, and stop signals.

use crate::{
    Shared, admin, lock,
    pairing::{Pin, PinDesk},
    priority,
    stream::rtsp_port,
};
use anyhow::{Context, Result, bail, ensure};
use butterpollo_crypto::pairing::validate_device_name;
use std::{
    ffi::OsString,
    fs::{DirBuilder, File, TryLockError},
    io::BufRead,
    net::{IpAddr, Ipv4Addr},
    num::NonZeroU16,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};
use tokio::signal::unix::{Signal, SignalKind, signal};

pub(crate) const HELP: &str = "\
rubylight-linux: streams games from this PC to Moonlight clients.
Needs an NVIDIA card, gamescope, PipeWire and a systemd user session. Video uses H.264 or
HEVC, 8 bits. Also listens 9, 10, 11 (UDP) and 21 (TCP) above the HTTP port.

Options:
  --bind <address>     This PC's address to listen on (default 127.0.0.1). Repeat it for
                       more addresses; the admin page and --announce use the first only
  --http-port <port>   Default 48989
  --https-port <port>  Default 48984
  --admin-port <port>  The admin page's port (default 48990)
  --name <name>        The name clients show (default \"<PC name> Rubylight\")
  --data-dir <folder>  Where paired devices are kept, readable only by you
                       (default ~/.local/share/rubylight-linux)
  --thread-priority <auto|off|nice>
                       Nice value of the video and audio threads, -20 to 19. auto (default)
                       uses -10 when the service has CAP_SYS_NICE, else leaves them alone
  --announce           Let clients on the same network find this server
  --help               Show this text

PINs are typed on the admin page or while the server runs, never given as an option.
";

const HTTP_PORT: NonZeroU16 = NonZeroU16::new(48989).unwrap();
const HTTPS_PORT: NonZeroU16 = NonZeroU16::new(48984).unwrap();
const ADMIN_PORT: NonZeroU16 = NonZeroU16::new(48990).unwrap();

#[derive(Debug)]
pub(crate) enum Command {
    Help,
    Run(Options),
}

#[derive(Debug)]
pub(crate) struct Options {
    /// One address of this PC, never all of them. The admin page is only here.
    pub(crate) bind: IpAddr,
    /// More addresses of this PC that clients can use.
    pub(crate) also: Vec<IpAddr>,
    pub(crate) http_port: NonZeroU16,
    pub(crate) https_port: NonZeroU16,
    pub(crate) admin_port: NonZeroU16,
    pub(crate) name: String,
    pub(crate) data_dir: PathBuf,
    pub(crate) announce: bool,
    pub(crate) thread_priority: priority::Setting,
}

pub(crate) fn parse(args: impl Iterator<Item = OsString>) -> Result<Command> {
    let mut args = args;
    let mut addresses = Vec::new();
    let (mut http_port, mut https_port) = (HTTP_PORT, HTTPS_PORT);
    let mut admin_port = ADMIN_PORT;
    let (mut name, mut data_dir) = (None, None);
    let mut announce = false;
    let mut thread_priority = priority::Setting::default();
    while let Some(option) = args.next() {
        let option = option
            .into_string()
            .ok()
            .context("an option is not valid text")?;
        let mut value = || {
            args.next()
                .with_context(|| format!("{option} needs a value"))
        };
        match option.as_str() {
            "--help" | "-h" => return Ok(Command::Help),
            "--announce" => announce = true,
            "--bind" => {
                let address = text(value()?)?
                    .parse::<IpAddr>()
                    .context("--bind needs an IP address")?
                    .to_canonical();
                ensure!(
                    !address.is_unspecified() && !address.is_multicast(),
                    "--bind needs one address of this PC, not all of them"
                );
                ensure!(!addresses.contains(&address), "--bind has {address} twice");
                addresses.push(address);
            }
            "--http-port" => http_port = port(value()?)?,
            "--https-port" => https_port = port(value()?)?,
            "--admin-port" => admin_port = port(value()?)?,
            "--thread-priority" => {
                thread_priority = text(value()?)?.parse().map_err(anyhow::Error::msg)?;
            }
            "--name" => name = Some(text(value()?)?),
            "--data-dir" => data_dir = Some(PathBuf::from(value()?)),
            _ => bail!("unknown option {option}"),
        }
    }
    let mut addresses = addresses.into_iter();
    let bind = addresses.next().unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
    let also = addresses.collect();
    ensure!(
        http_port != https_port,
        "the HTTP and HTTPS ports must differ"
    );
    let rtsp = rtsp_port(http_port.get()).context("the HTTP port is too high")?;
    ensure!(
        rtsp != https_port.get(),
        "the HTTPS port is needed for streaming; choose another"
    );
    ensure!(
        ![http_port.get(), https_port.get(), rtsp].contains(&admin_port.get()),
        "the admin page's port is used for streaming; choose another"
    );
    ensure!(
        !announce || !bind.is_loopback(),
        "--announce needs --bind with an address other devices can reach"
    );
    let name = name.unwrap_or_else(default_name);
    validate_device_name(&name).context("invalid --name")?;
    let data_dir = match data_dir {
        Some(folder) => folder,
        None => default_data_dir()?,
    };
    Ok(Command::Run(Options {
        bind,
        also,
        http_port,
        https_port,
        admin_port,
        name,
        data_dir,
        announce,
        thread_priority,
    }))
}

fn text(value: OsString) -> Result<String> {
    value
        .into_string()
        .ok()
        .context("an option's value is not valid text")
}

fn port(value: OsString) -> Result<NonZeroU16> {
    text(value)?
        .parse()
        .context("a port is a number from 1 to 65535")
}

fn default_name() -> String {
    let pc = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    match pc.trim().split('.').next() {
        Some(pc) if !pc.is_empty() => format!("{pc} Rubylight"),
        _ => "Rubylight".to_owned(),
    }
}

fn default_data_dir() -> Result<PathBuf> {
    let absolute = |variable| {
        std::env::var_os(variable)
            .map(PathBuf::from)
            .filter(|folder| folder.is_absolute())
    };
    absolute("XDG_DATA_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/share")))
        .map(|base| base.join("rubylight-linux"))
        .context("no home folder is set; give one with --data-dir")
}

/// The folder with this server's key and paired devices. Only its owner can read it, and one
/// server uses it at a time. Its files are protected by the folder, not one by one.
#[derive(Debug)]
pub(crate) struct DataFolder {
    path: PathBuf,
    _lock: File,
}

impl DataFolder {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let shown = path.display();
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
            .with_context(|| format!("could not create {shown}"))?;
        let folder = std::fs::symlink_metadata(path)?;
        ensure!(
            folder.is_dir(),
            "{shown} is a link or a file; a folder is needed"
        );
        let me = std::fs::metadata("/proc/self")
            .context("could not tell which user runs this")?
            .uid();
        ensure!(folder.uid() == me, "{shown} belongs to another user");
        ensure!(
            folder.mode() & 0o077 == 0,
            "other users can open {shown}, which holds this server's key; run: chmod 700 on it"
        );
        let lock = File::create(path.join("lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => bail!("another server already uses {shown}"),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
        Ok(Self {
            path: path.to_owned(),
            _lock: lock,
        })
    }

    pub(crate) fn file(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

/// Reads "<request number> <PIN>" lines and the admin page's codes from the terminal until it
/// closes, on a thread of its own because reading a terminal can't be interrupted.
pub(crate) fn read_input(host: Shared) -> Result<()> {
    std::thread::Builder::new()
        .name("pin-prompt".to_owned())
        .spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if let Some(code) = admin::Code::parse(line.trim()) {
                    match lock(&host.admin).approve(code) {
                        Ok(Some(kind)) => println!("{kind} may use the admin page."),
                        Ok(None) => println!("No browser shows that code."),
                        Err(error) => println!("{error:#}"),
                    }
                } else if !line.trim().is_empty() {
                    println!("{}", answer(&mut lock(&host.pins), &line));
                }
            }
            tracing::warn!("the terminal input closed; only the admin page takes PINs now");
        })?;
    Ok(())
}

/// Passes one typed line to the request it names, and says what happened without the PIN.
pub(crate) fn answer(pins: &mut PinDesk, line: &str) -> &'static str {
    let mut words = line.split_whitespace();
    let (Some(number), Some(pin), None) = (words.next(), words.next(), words.next()) else {
        return "Type the request number, a space and the PIN.";
    };
    let (Ok(number), Some(pin)) = (number.parse(), Pin::parse(pin)) else {
        return "Type the request number, a space and the PIN's four digits.";
    };
    if pins.answer(number, pin) {
        "PIN sent."
    } else {
        "No request with that number is waiting."
    }
}

/// Ctrl+C and the usual request to stop a program.
pub(crate) struct StopSignals {
    interrupt: Signal,
    terminate: Signal,
}

impl StopSignals {
    pub(crate) fn new() -> Result<Self> {
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
        })
    }

    pub(crate) async fn wait(&mut self) {
        tokio::select! {
            _ = self.interrupt.recv() => {}
            _ = self.terminate.recv() => {}
        }
    }
}
