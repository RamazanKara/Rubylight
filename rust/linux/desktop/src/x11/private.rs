//! One private X server for the lifetime of a Workstation worker. Keep the original connection
//! and a pidfd: a fresh server can have the same socket, display number, root and client IDs.
use anyhow::{Context, Result, ensure};
use std::{
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::net::UnixStream,
    },
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, Ordering},
    },
};
use x11rb::{
    connection::{Connection, RequestConnection},
    protocol::{
        Event, dri3,
        randr::{self, ConnectionExt as _, NotifyMask, Rotation, SetConfig},
        xproto::ConnectionExt as _,
    },
    reexports::x11rb_protocol::xauth::get_auth,
    rust_connection::{DefaultStream, RustConnection},
};

static WORKER: OnceLock<Weak<Server>> = OnceLock::new();

struct Server {
    pid: u32,
    lifetime: OwnedFd,
    number: u16,
    guard: RustConnection,
    output: String,
    fps: u32,
    on_card: bool,
    mode: Mutex<Mode>,
    retired: AtomicBool,
}

type Size = (u32, u32);

struct Mode {
    size: Size,
    revision: u64,
    // At most one extra mode beyond the owner's initial one, even across many resizes.
    added: Option<u32>,
}

#[derive(Clone)]
pub struct PrivateDisplay(Arc<Server>);

impl PartialEq for PrivateDisplay {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl PrivateDisplay {
    /// Xvfb's boot framebuffer bounds a single panel in either orientation.
    pub const MAX_EDGE: u32 = 3840;
    pub const MIN_EDGE: u32 = 240;

    /// Work monitors must fit the shared layout minimum and the H.264 4:2:0 encoder.
    pub fn supported_size(width: u32, height: u32) -> bool {
        [width, height]
            .into_iter()
            .all(|edge| (Self::MIN_EDGE..=Self::MAX_EDGE).contains(&edge) && edge.is_multiple_of(2))
    }

    fn open(server_pid: u32) -> Result<(OwnedFd, u16, RustConnection, u32)> {
        ensure!(WORKER.get().is_none() && (1..=i32::MAX as u32).contains(&server_pid));
        let number = std::env::var("DISPLAY")?
            .strip_prefix(':')
            .context("a local X server is required")?
            .parse::<u16>()?;
        ensure!(
            std::env::var_os("WAYLAND_DISPLAY").is_none()
                && std::env::var_os("WAYLAND_SOCKET").is_none()
                && std::env::var_os("XAUTHORITY").is_some()
        );
        // SAFETY: the syscall accepts a positive PID and zero flags, and returns a fresh fd.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, server_pid, 0) };
        ensure!(
            fd >= 0,
            "cannot pin the private X server: {}",
            std::io::Error::last_os_error()
        );
        // SAFETY: this is the unique owner of the newly opened pidfd.
        let lifetime = unsafe { OwnedFd::from_raw_fd(fd as i32) };
        let (guard, root) = connect(server_pid, number, &lifetime)?;
        Ok((lifetime, number, guard, root))
    }

    /// The owner sets the visible size before starting the window manager. Xvfb uses its
    /// boot framebuffer as a hard upper bound and may start with a smaller active CRTC.
    /// Programs that ask for the screen's rate learn `fps`.
    pub fn initialize(server_pid: u32, desired: Size, fps: u32) -> Result<()> {
        let (_lifetime, _, server, root) = Self::open(server_pid)?;
        configure(&server, root, None, (desired, fps), None)?;
        Ok(())
    }

    /// Called only in the worker, after its launcher proved ownership of the private server.
    pub fn pin(server_pid: u32) -> Result<Self> {
        let (lifetime, number, guard, root) = Self::open(server_pid)?;
        guard
            .randr_select_input(
                root,
                NotifyMask::SCREEN_CHANGE | NotifyMask::CRTC_CHANGE | NotifyMask::OUTPUT_CHANGE,
            )?
            .check()?;
        let outputs = super::read(&guard, root)?;
        let [output] = outputs.as_slice() else {
            anyhow::bail!("the private desktop needs exactly one output");
        };
        let screen = &guard.setup().roots[0];
        let size = (
            u32::from(screen.width_in_pixels),
            u32::from(screen.height_in_pixels),
        );
        ensure!(!output.name.is_empty() && output.transform == 0 && output.mode == size);
        let fps = (output.refresh_mhz + 500) / 1000;
        // Xvfb has no such extension: it draws on the processor.
        let on_card = guard
            .extension_information(dri3::X11_EXTENSION_NAME)?
            .is_some();
        let display = Self(Arc::new(Server {
            pid: server_pid,
            lifetime,
            number,
            guard,
            output: output.name.clone(),
            fps,
            on_card,
            mode: Mutex::new(Mode {
                size,
                revision: 0,
                added: None,
            }),
            retired: AtomicBool::new(false),
        }));
        display.check()?;
        ensure!(WORKER.set(Arc::downgrade(&display.0)).is_ok());
        Ok(display)
    }

    /// The worker's original display only. Never select a replacement from the environment.
    pub fn current() -> Result<Self> {
        let display = Self(
            WORKER
                .get()
                .and_then(Weak::upgrade)
                .context("no private X server")?,
        );
        display.check()?;
        Ok(display)
    }

    pub fn server_pid(&self) -> u32 {
        self.0.pid
    }
    /// Whether the X server draws on a graphics card and can share its pictures there.
    pub fn on_card(&self) -> bool {
        self.0.on_card
    }
    pub fn root(&self) -> u32 {
        self.0.guard.setup().roots[0].root
    }
    pub fn size(&self) -> Size {
        self.geometry().0
    }

    /// Even a return to the same resolution invalidates old surface and input coordinates.
    pub fn geometry(&self) -> (Size, u64) {
        let mode = self.0.mode.lock().expect("private display lock");
        (mode.size, mode.revision)
    }
    pub fn name(&self) -> &str {
        &self.0.output
    }

    /// The guard listens only for RandR changes. A lost connection, a server exit, or a
    /// topology change, even one subsequently reversed, retires the whole display lease.
    pub fn check(&self) -> Result<()> {
        let _mode = self.0.mode.lock().expect("private display lock");
        self.events(false)
    }

    fn events(&self, resizing: bool) -> Result<()> {
        let server = &self.0;
        ensure!(
            !server.retired.load(Ordering::Acquire),
            "the private display was retired"
        );
        if alive(&server.lifetime) {
            loop {
                match server.guard.poll_for_event() {
                    // X sends keyboard mapping changes to every connection.
                    Ok(Some(Event::MappingNotify(_))) => continue,
                    Ok(Some(Event::RandrNotify(_) | Event::RandrScreenChangeNotify(_)))
                        if resizing =>
                    {
                        continue;
                    }
                    Ok(None) if !server.retired.load(Ordering::Acquire) => return Ok(()),
                    _ => break,
                }
            }
        }
        server.retired.store(true, Ordering::Release);
        anyhow::bail!("the private X server closed or changed")
    }

    /// Called only when the worker has fenced active media and input. Serialize the guard
    /// with all readers. Only our own RandR events may be consumed during the server grab.
    pub fn resize(&self, previous: Size, desired: Size) -> Result<bool> {
        let mut mode = self.0.mode.lock().expect("private display lock");
        self.events(false)?;
        if previous != mode.size || !Self::supported_size(desired.0, desired.1) {
            return Ok(false);
        }
        if previous == desired {
            return Ok(true);
        }
        let c = &self.0.guard;
        let range = c.randr_get_screen_size_range(self.root())?.reply()?;
        if desired.0 > u32::from(range.max_width) || desired.1 > u32::from(range.max_height) {
            return Ok(false);
        }
        c.grab_server()?.check()?;
        let change: Result<_> = (|| {
            self.events(false)?;
            let added = configure(
                c,
                self.root(),
                Some(previous),
                (desired, self.0.fps),
                mode.added,
            )?;
            self.events(true)?;
            Ok(added)
        })();
        let updated: Result<_> = (|| {
            // Always release the server, including when a mode request failed.
            c.ungrab_server()?.check()?;
            mode.added = change?;
            mode.size = desired;
            mode.revision += 1;
            self.events(false)?;
            Ok(true)
        })();
        updated.inspect_err(|_| self.0.retired.store(true, Ordering::Release))
    }

    pub fn connect(&self) -> Result<(RustConnection, u32)> {
        self.check()?;
        let server = &self.0;
        let (c, root) = connect(server.pid, server.number, &server.lifetime)
            .inspect_err(|_| server.retired.store(true, Ordering::Release))?;
        ensure!(root == self.root());
        self.check()?;
        Ok((c, root))
    }
}

fn alive(lifetime: &OwnedFd) -> bool {
    let mut fd = libc::pollfd {
        fd: lifetime.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: fd is borrowed from the live server and the array has one entry.
    unsafe { libc::poll(&mut fd, 1, 0) == 0 }
}

fn connect(pid: u32, number: u16, lifetime: &OwnedFd) -> Result<(RustConnection, u32)> {
    let socket = UnixStream::connect(format!("/tmp/.X11-unix/X{number}"))?;
    let mut peer = libc::ucred {
        pid: 0,
        uid: u32::MAX,
        gid: u32::MAX,
    };
    let mut size = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the socket is live and peer has exactly the size passed to getsockopt.
    let ok = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut peer).cast(),
            &mut size,
        ) == 0
            && peer.uid == libc::geteuid()
    };
    ensure!(
        ok && size as usize == size_of::<libc::ucred>()
            && peer.pid == pid as i32
            && alive(lifetime),
        "the private X server's owner changed"
    );
    // Verify the peer before sending the worker's cookie. Never try TCP or anonymous setup.
    let (stream, (family, address)) = DefaultStream::from_unix_stream(socket)?;
    let (name, data) = get_auth(family, &address, number)?.context("no private X authority")?;
    ensure!(name == b"MIT-MAGIC-COOKIE-1" && data.len() == 16);
    let c = RustConnection::connect_to_stream_with_auth_info(stream, 0, name, data)?;
    ensure!(c.setup().roots.len() == 1);
    let root = c.setup().roots[0].root;
    Ok((c, root))
}

/// A mode's pictures a second, rounded.
fn rate(mode: &randr::ModeInfo) -> u32 {
    let dots = u64::from(mode.htotal) * u64::from(mode.vtotal);
    if dots == 0 {
        return 0;
    }
    ((u64::from(mode.dot_clock) + dots / 2) / dots) as u32
}

fn configure(
    c: &RustConnection,
    root: u32,
    previous: Option<Size>,
    (desired, fps): (Size, u32),
    old: Option<u32>,
) -> Result<Option<u32>> {
    ensure!(PrivateDisplay::supported_size(desired.0, desired.1));
    let now = c.get_geometry(root)?.reply()?;
    let before = (u32::from(now.width), u32::from(now.height));
    let res = c.randr_get_screen_resources_current(root)?.reply()?;
    let (&[output], &[crtc]) = (res.outputs.as_slice(), res.crtcs.as_slice()) else {
        anyhow::bail!("the private X server must have a single panel");
    };
    let info = c
        .randr_get_output_info(output, res.config_timestamp)?
        .reply()?;
    let current = c.randr_get_crtc_info(crtc, res.config_timestamp)?.reply()?;
    ensure!(
        info.status == SetConfig::SUCCESS
            && info.crtc == crtc
            && current.status == SetConfig::SUCCESS
            && current.outputs == [output]
            && current.x == 0
            && current.y == 0
            && current.rotation == Rotation::ROTATE0
    );
    if let Some(expected) = previous {
        ensure!(before == expected && (current.width, current.height) == (now.width, now.height));
    }

    let (width, height) = (desired.0 as u16, desired.1 as u16);
    let known = res.modes.iter().find(|mode| {
        (mode.width, mode.height) == (width, height)
            && info.modes.contains(&mode.id)
            && rate(mode) == fps
    });
    let mode = if let Some(mode) = known {
        mode.id
    } else {
        // A panel that nobody sees has no blanking periods.
        let name = format!("Work-{width}x{height}");
        let mode = randr::ModeInfo {
            width,
            height,
            dot_clock: u32::from(width) * u32::from(height) * fps,
            hsync_start: width,
            hsync_end: width,
            htotal: width,
            vsync_start: height,
            vsync_end: height,
            vtotal: height,
            name_len: name.len() as u16,
            ..Default::default()
        };
        let id = c
            .randr_create_mode(root, mode, name.as_bytes())?
            .reply()?
            .mode;
        c.randr_add_output_mode(output, id)?.check()?;
        id
    };

    // Grow first so the new mode fits. Shrink last so the panel never goes offline.
    let set_root = |(w, h): Size| -> Result<()> {
        let mm = |pixels| (pixels * 254u32 + 480) / 960;
        c.randr_set_screen_size(root, w as u16, h as u16, mm(w), mm(h))?
            .check()?;
        Ok(())
    };
    let larger = (before.0.max(desired.0), before.1.max(desired.1));
    if before != larger {
        set_root(larger)?;
    }
    let timestamp = c
        .randr_get_screen_resources_current(root)?
        .reply()?
        .config_timestamp;
    let set = c
        .randr_set_crtc_config(
            crtc,
            x11rb::CURRENT_TIME,
            timestamp,
            0,
            0,
            mode,
            Rotation::ROTATE0,
            &[output],
        )?
        .reply()?;
    ensure!(
        set.status == SetConfig::SUCCESS,
        "the private display refused the mode"
    );
    if larger != desired {
        set_root(desired)?;
    }
    if let Some(id) = old {
        c.randr_delete_output_mode(output, id)?.check()?;
        c.randr_destroy_mode(id)?.check()?;
    }
    let final_size = c.get_geometry(root)?.reply()?;
    let current = c.randr_get_screen_resources_current(root)?.reply()?;
    let applied = c
        .randr_get_crtc_info(crtc, current.config_timestamp)?
        .reply()?;
    ensure!(
        (final_size.width, final_size.height) == (width, height)
            && current.outputs == [output]
            && current.crtcs == [crtc]
            && applied.status == SetConfig::SUCCESS
            && applied.mode == mode
            && applied.outputs == [output]
            && (applied.x, applied.y, applied.width, applied.height) == (0, 0, width, height)
    );
    Ok(known.is_none().then_some(mode))
}
