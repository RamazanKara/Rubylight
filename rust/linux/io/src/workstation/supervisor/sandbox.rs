//! Start a same-user desktop with its own X server, IPC, network and mount
//! namespaces. Only the Documents folder survives. The signed-in desktop's
//! runtime, clipboard, display, home, session bus and devices are absent.
use super::{WorkstationMedia, setup};
use crate::{process, user_folder::open_below};
use anyhow::{Context, Result, bail, ensure};
use rustix::process::{Signal, getegid, geteuid, getsid, pidfd_send_signal};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{Seek, Write},
    os::{
        fd::{AsFd, AsRawFd, OwnedFd},
        unix::{fs::MetadataExt, process::CommandExt},
    },
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use zbus::zvariant::OwnedObjectPath;

pub(super) const OWNER: &str = "--work-private-desktop";
pub(super) const WORKER: &str = "--work-private-worker";

use butterpollo_media_policy::workstation::playback::PLAYBACK_FENCE_BOUND;

/// One uncached reply from the pinned graphical login. Missing fields are an
/// error, including the booleans whose default would otherwise admit a caller.
/// Whether the screen is locked is not asked: Work has its own X server and
/// input, and a lock only disconnects devices.
#[derive(zbus::zvariant::DeserializeDict, zbus::zvariant::Type)]
#[zvariant(
    signature = "dict",
    rename_all = "PascalCase",
    crate = "zbus::zvariant"
)]
struct LoginStatus {
    user: (u32, OwnedObjectPath),
    seat: (String, OwnedObjectPath),
    leader: u32,
    timestamp_monotonic: u64,
    #[zvariant(rename = "Type")]
    kind: String,
    active: bool,
    remote: bool,
}

impl LoginStatus {
    fn read(signals: &mut process::SessionSignals) -> Result<Self> {
        let status: Self = signals.login_properties()?.body().deserialize()?;
        ensure!(
            status.user.0 != 0
                && status.user.0 == geteuid().as_raw()
                && !matches!(status.leader, 0 | u32::MAX)
                && status.timestamp_monotonic != 0
                && status.seat.0 == "seat0"
                && matches!(status.kind.as_str(), "x11" | "wayland")
                && !status.remote,
            "Work needs a local graphical login"
        );
        Ok(status)
    }
}

/// A new login by the same UID must never inherit the previous desktop.
pub(super) struct Login {
    pub leader: u32,
    pub uid: u32,
    since: u64,
    handle: OwnedFd,
    watch: std::sync::Mutex<Option<LoginWatch>>,
}

struct LoginWatch {
    signals: process::SessionSignals,
    verified: Option<Instant>,
}

impl LoginWatch {
    fn active(&mut self, login: &Login, watched: bool) -> Result<bool> {
        // Only high-rate operations use the most recent full verification.
        // Any signal, invalidation, or overdue observation forces a new one.
        if watched
            && self
                .verified
                .is_some_and(|at| at.elapsed() < PLAYBACK_FENCE_BOUND)
            && self.signals.unchanged()?
        {
            return Ok(true);
        }
        self.verified = None;
        let (active, began) = fresh_login(|| {
            let status = LoginStatus::read(&mut self.signals)?;
            ensure!(
                status.user.0 == login.uid
                    && status.leader == login.leader
                    && status.timestamp_monotonic == login.since,
                "the graphical login changed"
            );
            Ok(status.active)
        })?;
        self.verified = active.then_some(began);
        Ok(active)
    }
}

// A late positive reply cannot authorize media. Ask the same pinned login
// again, without ever retrying a change of identity or a lost subscription.
fn fresh_login(mut read: impl FnMut() -> Result<bool>) -> Result<(bool, Instant)> {
    let began = Instant::now();
    let active = read()?;
    if !active || began.elapsed() < PLAYBACK_FENCE_BOUND {
        return Ok((active, began));
    }
    let began = Instant::now();
    let active = read()?;
    ensure!(
        began.elapsed() < PLAYBACK_FENCE_BOUND,
        "the graphical login stopped responding"
    );
    Ok((active, began))
}

#[test]
fn a_slow_login_reply_needs_a_fresh_verification() {
    let mut reads = 0;
    let (active, _) = fresh_login(|| {
        reads += 1;
        if reads == 1 {
            std::thread::sleep(PLAYBACK_FENCE_BOUND);
        }
        Ok(reads == 1)
    })
    .unwrap();
    assert!(!active);
    assert_eq!(reads, 2);
    assert!(fresh_login(|| bail!("login removed")).is_err());
}

impl Login {
    pub fn current() -> Result<Self> {
        let mut signals = process::SessionSignals::pin_login(Duration::from_secs(2))?;
        let began = Instant::now();
        let status = LoginStatus::read(&mut signals)?;
        let handle = process::pidfd(status.leader)?;
        ensure!(
            status.active
                && !process::console_moved_on()
                && !process::wait_fd(&handle, Duration::ZERO)
                && began.elapsed() < PLAYBACK_FENCE_BOUND,
            "Work needs an active graphical login"
        );
        Ok(Self {
            uid: status.user.0,
            leader: status.leader,
            since: status.timestamp_monotonic,
            handle,
            watch: std::sync::Mutex::new(Some(LoginWatch {
                signals,
                verified: Some(began),
            })),
        })
    }

    /// The same login, still active on this PC. `watched` allows the most
    /// recent full verification for high-rate operations.
    pub fn recheck(&self, watched: bool) -> Result<()> {
        let mut pin = self
            .watch
            .lock()
            .map_err(|_| anyhow::anyhow!("login watch stopped"))?;
        let active = pin
            .as_mut()
            .context("lost the graphical login")?
            .active(self, watched);
        // Losing a subscription is terminal.
        let active = active.inspect_err(|_| *pin = None)?;
        ensure!(
            active
                && !process::console_moved_on()
                && !process::wait_fd(&self.handle, Duration::ZERO),
            "Work needs the same active graphical login"
        );
        Ok(())
    }
}

/// The lock of the one Work desktop, and the profile folder. Bubblewrap keeps the lock open where
/// the apps can reach it through /proc, so it is a file and never the folder: from a
/// folder's handle `..` leads out of the sandbox.
fn idle(profile: &Path, timeout: Duration) -> Result<(File, File)> {
    use rustix::fs::{AtFlags, Mode, OFlags, chmodat, openat};
    let root = setup::pin_policy(profile, true)?;
    // The apps can change the file through that handle, so neither its mode nor its content counts.
    let _ = chmodat(
        &root,
        "work.lock",
        Mode::from_raw_mode(0o600),
        AtFlags::empty(),
    );
    let hold = File::from(openat(
        &root,
        "work.lock",
        OFlags::RDONLY | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o600),
    )?);
    let meta = hold.metadata()?;
    ensure!(
        meta.is_file() && meta.uid() == geteuid().as_raw(),
        "the Work lock is not the host's own file"
    );
    let until = Instant::now() + timeout;
    loop {
        match hold.try_lock() {
            Ok(()) => return Ok((hold, root)),
            // pidfd readiness can precede the last fput of bwrap's sync fd.
            // Only cleanup waits. A competing start must refuse immediately.
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(error) => return Err(error).context("the previous Work desktop is still open"),
        }
    }
}

pub(super) fn closed(profile: &Path, patient: bool) -> Result<()> {
    let wait = if patient {
        Duration::from_millis(250)
    } else {
        Duration::ZERO
    };
    idle(profile, wait).map(drop)
}

const DIRECTORY: &str = "Work Documents";
fn documents(root: &File) -> Result<File> {
    use rustix::fs::{Mode, mkdirat};
    match mkdirat(root, DIRECTORY, Mode::from_raw_mode(0o700)) {
        Ok(()) | Err(rustix::io::Errno::EXIST) => (),
        Err(e) => return Err(e.into()),
    }
    let dir = open_below(root, &[DIRECTORY], libc::O_RDONLY | libc::O_DIRECTORY)?;
    let meta = dir.metadata()?;
    ensure!(
        meta.uid() == geteuid().as_raw() && meta.mode() & 0o077 == 0,
        "Work Documents must be private"
    );
    Ok(dir)
}

fn contents(text: &str) -> Result<File> {
    let mut file = tempfile::tempfile()?;
    file.write_all(text.as_bytes())?;
    file.rewind()?;
    Ok(file)
}

/// Bubblewrap with this PC's programs and none of its files, devices or networks but `card`, a
/// graphics card's render node.
fn empty_desktop(peer: WorkstationMedia, card: Option<&Path>) -> Result<Command> {
    let mut command = Command::new("/usr/bin/bwrap");
    command
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::from(peer.into_fd()))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .args([
            "--die-with-parent",
            "--new-session",
            "--unshare-user",
            "--disable-userns",
            "--unshare-pid",
            "--unshare-ipc",
            "--unshare-uts",
            "--unshare-net",
            "--cap-drop",
            "ALL",
            "--hostname",
            "rubylight-work",
            "--clearenv",
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/bin",
            "/bin",
            "--symlink",
            "usr/sbin",
            "/sbin",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--tmpfs",
            "/tmp",
            "--tmpfs",
            "/run",
            "--dir",
            "/var/tmp",
            "--perms",
            "0700",
            "--dir",
            "/run/work",
            "--perms",
            "0700",
            "--dir",
            "/home/work",
            "--dir",
            "/home/work/.config",
            "--dir",
            "/var/lib/dbus",
            "--symlink",
            "/etc/machine-id",
            "/var/lib/dbus/machine-id",
        ]);
    for name in [
        "machine-id",
        "os-release",
        "ld.so.cache",
        "fonts",
        "localtime",
        "protocols",
        "services",
        "nsswitch.conf",
        "mime.types",
        "xdg/openbox",
        // Where some systems and NVIDIA's packages keep which driver is used.
        "alternatives",
        "egl",
        "glvnd",
        "vulkan",
    ] {
        let path = format!("/etc/{name}");
        command.args(["--ro-bind-try", &path, &path]);
    }
    if let Some(node) = card {
        command.args(super::card::access(node)?);
    }
    for (k, v) in [
        ("PATH", "/usr/bin:/bin"),
        ("HOME", "/home/work"),
        ("USER", "work"),
        ("LOGNAME", "work"),
        ("LANG", "C.UTF-8"),
        ("XDG_RUNTIME_DIR", "/run/work"),
        ("XDG_CONFIG_HOME", "/home/work/.config"),
        ("XDG_SESSION_TYPE", "x11"),
        ("DISPLAY", ":19"),
        ("XAUTHORITY", "/run/work/Xauthority"),
        ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/work/bus"),
        ("PIPEWIRE_REMOTE", "pipewire-0"),
        ("PULSE_SERVER", "unix:/run/work/pulse/native"),
        ("LIBGL_ALWAYS_SOFTWARE", "1"),
    ] {
        command.args(["--setenv", k, v]);
    }
    Ok(command)
}

/// Gives a sandbox `files` and nothing else that this process has open.
fn hand_over<const N: usize>(command: &mut Command, files: &[File; N]) {
    let fds = files.each_ref().map(AsRawFd::as_raw_fd);
    // SAFETY: the post-fork child only invokes descriptor syscalls. The
    // explicitly inherited handles stay open until spawn completes.
    unsafe {
        command.pre_exec(move || {
            if libc::syscall(
                libc::SYS_close_range,
                3u32,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) < 0
            {
                return Err(std::io::Error::last_os_error());
            }
            for fd in fds {
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
}

/// The one Work desktop's place, taken before anything of it starts.
pub(super) struct Desk {
    hold: File,
    documents: File,
    pinned: super::share::Documents,
}
impl Desk {
    /// `patience`: for the end of a desktop that was just stopped.
    pub fn take(profile: &Path, patience: Duration) -> Result<Self> {
        let (hold, root) = idle(profile, patience)?;
        let documents = documents(&root)?;
        Ok(Self {
            pinned: super::share::Documents::pin(documents.try_clone()?, profile.join(DIRECTORY))?,
            hold,
            documents,
        })
    }
}

pub(super) struct Sandbox {
    documents: Option<std::sync::Arc<super::share::Documents>>,
    launcher: OwnedFd,
}

impl Sandbox {
    /// `card`: the render node of the graphics card that Work uses, if it uses one.
    pub fn spawn(desk: Desk, card: Option<&Path>, peer: WorkstationMedia) -> Result<Self> {
        let Desk {
            hold,
            documents,
            pinned,
        } = desk;
        let uid = geteuid().as_raw();
        let gid = getegid().as_raw();
        let passwd = contents(&format!("work:x:{uid}:{gid}:Work:/home/work:/bin/sh\n"))?;
        let group = contents(&format!("work:x:{gid}:\n"))?;
        let binary = File::open("/proc/self/exe")?;
        let mut command = empty_desktop(peer, card)?;
        let files = [hold, documents, binary, passwd, group];
        let fds = files.each_ref().map(AsRawFd::as_raw_fd);
        command.args([
            "--sync-fd",
            &fds[0].to_string(),
            "--bind-fd",
            &fds[1].to_string(),
            super::service::bulk::DOCUMENTS,
            "--ro-bind-fd",
            &fds[2].to_string(),
            "/run/rubylight",
            "--ro-bind-data",
            &fds[3].to_string(),
            "/etc/passwd",
            "--ro-bind-data",
            &fds[4].to_string(),
            "/etc/group",
        ]);
        command.args([
            "--chdir",
            super::service::bulk::DOCUMENTS,
            "--",
            "/run/rubylight",
            OWNER,
        ]);
        hand_over(&mut command, &files);
        Ok(Self {
            launcher: Self::start(command, files)?,
            documents: Some(std::sync::Arc::new(pinned)),
        })
    }

    /// A sandbox with the graphics card and nothing of Work's, to try the card in.
    pub fn for_trying(card: &Path, peer: WorkstationMedia) -> Result<Self> {
        let files = [File::open("/proc/self/exe")?];
        let mut command = empty_desktop(peer, Some(card))?;
        command.args([
            "--ro-bind-fd",
            &files[0].as_raw_fd().to_string(),
            "/run/rubylight",
            "--",
            "/run/rubylight",
            super::card::TRY,
        ]);
        hand_over(&mut command, &files);
        Ok(Self {
            launcher: Self::start(command, files)?,
            documents: None,
        })
    }

    fn start<const N: usize>(mut command: Command, files: [File; N]) -> Result<OwnedFd> {
        // PR_SET_PDEATHSIG follows the thread that forks. Keep that thread
        // alive through desktop detach, client reconnect and confirmed end.
        let (ready, rx) = std::sync::mpsc::sync_channel(0);
        std::thread::Builder::new()
            .name("work-desktop".into())
            .spawn(move || {
                let result = command.spawn();
                drop(files);
                drop(command);
                match result {
                    Err(e) => {
                        let _ = ready.send(Err(e));
                    }
                    Ok(mut child) => {
                        let pin = process::pidfd(child.id());
                        let failed = pin.is_err();
                        if ready.send(pin).is_err() || failed {
                            let _ = child.kill();
                        }
                        let _ = child.wait();
                    }
                }
            })?;
        Ok(rx.recv_timeout(Duration::from_secs(5))??)
    }
    pub fn documents(&self) -> Result<&std::sync::Arc<super::share::Documents>> {
        self.documents.as_ref().context("no Work Documents here")
    }
    pub fn exited(&self, timeout: Duration) -> bool {
        process::wait_fd(&self.launcher, timeout)
    }
    pub fn stop(&self) {
        if !self.exited(Duration::ZERO) {
            let _ = pidfd_send_signal(&self.launcher, Signal::KILL);
        }
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        self.stop();
    }
}

const NS: [&str; 6] = ["user", "pid", "mnt", "net", "ipc", "uts"];
#[derive(Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Hello {
    pub local_pid: u32,
    ns: [u64; NS.len()],
}
impl Hello {
    fn of(pid: u32) -> Result<Self> {
        let mut ns = [0; NS.len()];
        for (v, name) in ns.iter_mut().zip(NS) {
            *v = fs::metadata(format!("/proc/{pid}/ns/{name}"))?.ino();
        }
        Ok(Self { local_pid: pid, ns })
    }
    pub fn start(pipe: &WorkstationMedia) -> Result<()> {
        let here = Self::of(std::process::id())?;
        // An inherited control peer lives outside this PID namespace. A
        // local caller passing a shell or a socket from this login is refused.
        let peer = crate::ipc::credentials(&pipe.as_fd())?;
        ensure!(
            peer.pid == 0
                && peer.uid == geteuid().as_raw()
                && here.local_pid > 1
                && !geteuid().is_root()
        );
        device_lease()?;
        no_way_out()?;
        pipe.write(&here, Instant::now() + Duration::from_secs(3))
    }
}

/// A host-side pin on the actual sender, even through the intervening
/// bubblewrap processes. Socketpair SO_PEERCRED alone would name the host.
pub(super) struct Peer {
    pub pid: u32,
    pub session: u32,
    pub uid: u32,
    pub created: u64,
    pub logon: u64,
    ns: [u64; NS.len()],
    pub handle: OwnedFd,
}
impl Peer {
    pub fn channel() -> Result<(WorkstationMedia, WorkstationMedia)> {
        let (host, child) = WorkstationMedia::pair()?;
        rustix::net::sockopt::set_socket_passcred(&host, true)?;
        Ok((host, child))
    }
    pub fn pin(pipe: &WorkstationMedia, owner: Option<&Self>) -> Result<Self> {
        let (hello, fd, credentials) =
            pipe.accept::<Hello>(Instant::now() + Duration::from_secs(8))?;
        let credentials = credentials.context("missing Work helper credentials")?;
        let sender = credentials.pid;
        let pid = sender.as_raw_nonzero().get() as u32;
        let handle = process::pidfd(pid)?;
        let uid = credentials.uid.as_raw();
        ensure!(
            fd.is_none()
                && hello.local_pid > 1
                && uid != 0
                && uid == geteuid().as_raw()
                && credentials.gid == getegid()
        );
        let own = fs::metadata("/proc/self/exe")?;
        let found = fs::metadata(format!("/proc/{pid}/exe"))?;
        ensure!((own.dev(), own.ino()) == (found.dev(), found.ino()));
        let status = fs::read_to_string(format!("/proc/{pid}/status"))?;
        let local = status
            .lines()
            .find_map(|s| s.strip_prefix("NSpid:"))
            .and_then(|s| s.split_ascii_whitespace().next_back())
            .and_then(|s| s.parse().ok());
        ensure!(local == Some(hello.local_pid));
        let ns = Hello::of(pid)?.ns;
        ensure!(
            ns == hello.ns
                && ns
                    .into_iter()
                    .zip(Hello::of(std::process::id())?.ns)
                    .all(|(a, b)| a != b)
        );
        let session = getsid(Some(sender))?.as_raw_nonzero().get() as u32;
        let info = process::stat(pid).context("Work helper left")?;
        if let Some(owner) = owner {
            ensure!(
                owner.alive()
                    && ns == owner.ns
                    && session == owner.session
                    && info.parent == owner.pid
            );
        } else if session == getsid(None)?.as_raw_nonzero().get() as u32 {
            bail!("Work needs a separate session")
        }
        let peer = Self {
            pid,
            uid,
            handle,
            session,
            created: info.started,
            logon: ns[1],
            ns,
        };
        ensure!(peer.alive() && peer.created != 0);
        rustix::net::sockopt::set_socket_passcred(pipe, false)?;
        Ok(peer)
    }
    pub fn alive(&self) -> bool {
        !process::wait_fd(&self.handle, Duration::ZERO)
    }
}

/// Once the supervisor has inspected /proc, keep applications from opening
/// the worker's file descriptors or attaching a debugger to its control loop.
pub(super) fn protect() -> Result<()> {
    // SAFETY: PR_SET_DUMPABLE accepts an integer flag, no memory arguments.
    let result = unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) };
    ensure!(result == 0, "cannot protect Work helper handles");
    Ok(())
}

/// Bubblewrap's own process stays open to the apps' /proc. A folder among its handles would lead
/// back to the PC's files, so Work refuses to start with one.
fn no_way_out() -> Result<()> {
    // It closes the ones it set the sandbox up with right after it started this program.
    let until = Instant::now() + Duration::from_millis(200);
    while folder_in_reach()? {
        ensure!(
            Instant::now() < until,
            "the private desktop can reach a folder of this PC"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}
fn folder_in_reach() -> Result<bool> {
    let handles = match fs::read_dir("/proc/1/fd") {
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return Ok(false),
        handles => handles?,
    };
    for handle in handles {
        let path = handle?.path();
        if fs::metadata(&path).is_ok_and(|meta| meta.is_dir()) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn device_lease() -> Result<u64> {
    for path in [
        "/dev/input",
        "/dev/uinput",
        "/dev/uhid",
        "/run/user",
        "/run/dbus/system_bus_socket",
    ] {
        ensure!(
            !Path::new(path).try_exists()?,
            "non-private worker environment"
        );
    }
    super::card::only_one_in_reach()?;
    let status = fs::read_to_string("/proc/self/status")?;
    ensure!(
        status.lines().any(|s| s == "NoNewPrivs:\t1")
            && status.lines().any(|s| s == "CapEff:\t0000000000000000")
    );
    Ok(fs::metadata("/proc/self/ns/mnt")?.ino())
}
