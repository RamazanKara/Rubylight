//! The compositor's side of the Wayland protocols Xwayland uses for a desktop in one window.
//! Buffers are taken and given back unseen: Work reads the desktop from the X server itself.
use super::layouts;
use anyhow::{Context, Result};
use rustix::{
    event::{PollFd, PollFlags, poll},
    fs::{MemfdFlags, memfd_create},
};
use std::{
    fs::File,
    io::Write,
    os::{
        fd::AsFd,
        unix::{fs::MetadataExt, net::UnixStream},
    },
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use wayland_protocols::{
    wp::linux_dmabuf::zv1::server::{
        zwp_linux_buffer_params_v1::{self, ZwpLinuxBufferParamsV1 as Params},
        zwp_linux_dmabuf_feedback_v1::{self, ZwpLinuxDmabufFeedbackV1 as Feedback},
        zwp_linux_dmabuf_v1::{self, ZwpLinuxDmabufV1 as Dmabuf},
    },
    xdg::shell::server::{
        xdg_popup::{self, XdgPopup},
        xdg_positioner::{self, XdgPositioner},
        xdg_surface::{self, XdgSurface},
        xdg_toplevel::{self, XdgToplevel},
        xdg_wm_base::{self, XdgWmBase},
    },
};
use wayland_server::{
    Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, New, Resource,
    backend::{ClientData, ClientId, DisconnectReason},
    protocol::{
        wl_buffer::{self, WlBuffer},
        wl_callback::{self, WlCallback},
        wl_compositor::{self, WlCompositor},
        wl_region::{self, WlRegion},
        wl_shm::{self, WlShm},
        wl_shm_pool::{self, WlShmPool},
        wl_surface::{self, WlSurface},
    },
};

/// `DMA_BUF` version 4 names the card, which is how Xwayland finds it.
const DMABUF_VERSION: u32 = 4;

/// Serves one client until it goes.
pub(super) fn serve(client: UnixStream, node: &Path, fps: u32) -> Result<()> {
    let card = File::options()
        .read(true)
        .write(true)
        .open(node)
        .with_context(|| format!("cannot open {}", node.display()))?;
    let formats = layouts::drawn(&card)?;
    let mut display = Display::<Screen>::new()?;
    let mut handle = display.handle();
    handle.create_global::<Screen, WlCompositor, ()>(5, ());
    handle.create_global::<Screen, WlShm, ()>(1, ());
    handle.create_global::<Screen, XdgWmBase, ()>(2, ());
    handle.create_global::<Screen, Dmabuf, ()>(DMABUF_VERSION, ());
    // No `linux-drm-syncobj`: with it a program's picture would come with a point to wait for. Without
    // it the X server leaves the waiting to the driver or finishes the picture first.
    let screen = Screen::new(&card, &formats, fps)?;
    run(&mut display, &mut handle, client, screen)
}

fn run(
    display: &mut Display<Screen>,
    handle: &mut DisplayHandle,
    client: UnixStream,
    mut screen: Screen,
) -> Result<()> {
    let left = Arc::new(Left::default());
    handle.insert_client(client, left.clone())?;
    loop {
        display.flush_clients()?;
        if left.0.load(Ordering::Acquire) {
            return Ok(());
        }
        let wait = screen
            .pace
            .due()
            .map(|due| due.saturating_duration_since(Instant::now()))
            .map(TryInto::try_into)
            .transpose()?;
        match poll(
            &mut [PollFd::from_borrowed_fd(display.as_fd(), PollFlags::IN)],
            wait.as_ref(),
        ) {
            Ok(_) | Err(rustix::io::Errno::INTR) => (),
            Err(error) => return Err(error.into()),
        }
        display.dispatch_clients(&mut screen)?;
        screen.pace.tell(Instant::now());
    }
}

/// Xwayland has left, or sent something that isn't Wayland.
#[derive(Default)]
struct Left(AtomicBool);
impl ClientData for Left {
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {
        self.0.store(true, Ordering::Release);
    }
}

/// When the next picture may be drawn: as often as Work shows one, and at once after a pause.
struct Pace {
    began: Instant,
    period: Duration,
    next: Instant,
    waiting: Vec<WlCallback>,
}
impl Pace {
    fn new(fps: u32) -> Self {
        let now = Instant::now();
        Self {
            began: now,
            period: Duration::from_secs(1) / fps,
            next: now,
            waiting: vec![],
        }
    }
    fn due(&self) -> Option<Instant> {
        (!self.waiting.is_empty()).then_some(self.next)
    }
    fn tell(&mut self, now: Instant) {
        if self.due().is_none_or(|due| now < due) {
            return;
        }
        self.next = following(self.next, now, self.period);
        let time = now.duration_since(self.began).as_millis() as u32;
        for callback in self.waiting.drain(..) {
            callback.done(time);
        }
    }
}
/// The slot after the one that was due at `due`. A late start doesn't shift the ones after it.
fn following(due: Instant, now: Instant, period: Duration) -> Instant {
    let next = due + period;
    if next <= now { now + period } else { next }
}

struct Screen {
    /// `dev_t` of the card's node.
    device: [u8; 8],
    /// The formats and layouts as the protocol wants them: a file of 16 bytes for each.
    table: File,
    entries: u16,
    pace: Pace,
}

fn table(formats: &[(u32, u64)]) -> Vec<u8> {
    formats
        .iter()
        .flat_map(|(format, layout)| {
            let mut entry = [0; 16];
            entry[..4].copy_from_slice(&format.to_ne_bytes());
            entry[8..].copy_from_slice(&layout.to_ne_bytes());
            entry
        })
        .collect()
}

impl Screen {
    fn new(card: &File, formats: &[(u32, u64)], fps: u32) -> Result<Self> {
        let mut file = File::from(memfd_create("layouts", MemfdFlags::CLOEXEC)?);
        file.write_all(&table(formats))?;
        Ok(Self {
            device: card.metadata()?.rdev().to_ne_bytes(),
            table: file,
            entries: formats.len().try_into()?,
            pace: Pace::new(fps),
        })
    }
    fn describe(&self, feedback: &Feedback) {
        feedback.format_table(self.table.as_fd(), u32::from(self.entries) * 16);
        feedback.main_device(self.device.to_vec());
        feedback.tranche_target_device(self.device.to_vec());
        feedback.tranche_flags(zwp_linux_dmabuf_feedback_v1::TrancheFlags::empty());
        feedback.tranche_formats((0..self.entries).flat_map(u16::to_ne_bytes).collect());
        feedback.tranche_done();
        feedback.done();
    }
}

#[derive(Default)]
struct Surface {
    /// Attached since the last commit. `Some(None)` takes the picture away.
    attached: Option<Option<WlBuffer>>,
    shown: Option<WlBuffer>,
    callbacks: Vec<WlCallback>,
    window: Option<(XdgSurface, XdgToplevel)>,
    configured: bool,
}
type Picture = Mutex<Surface>;

impl Surface {
    fn commit(&mut self, pace: &mut Pace) {
        if let Some((surface, window)) = &self.window
            && !self.configured
        {
            // No size: Xwayland keeps the one it was started with.
            window.configure(0, 0, vec![]);
            surface.configure(1);
            self.configured = true;
        }
        if let Some(attached) = self.attached.take()
            // The same buffer again keeps being shown.
            && attached != self.shown
            && let Some(before) = std::mem::replace(&mut self.shown, attached)
        {
            before.release();
        }
        pace.waiting.append(&mut self.callbacks);
    }
}

macro_rules! global {
    ($kind:ty) => {
        impl GlobalDispatch<$kind, ()> for Screen {
            fn bind(
                _: &mut Self,
                _: &DisplayHandle,
                _: &Client,
                new: New<$kind>,
                _: &(),
                init: &mut DataInit<'_, Self>,
            ) {
                init.init(new, ());
            }
        }
    };
}
/// Requests that change nothing here.
macro_rules! ignore {
    ($kind:ty, $module:ident, $data:ty) => {
        impl Dispatch<$kind, $data> for Screen {
            fn request(
                _: &mut Self,
                _: &Client,
                _: &$kind,
                _: $module::Request,
                _: &$data,
                _: &DisplayHandle,
                _: &mut DataInit<'_, Self>,
            ) {
            }
        }
    };
}
global!(WlCompositor);
global!(XdgWmBase);
global!(Dmabuf);
ignore!(WlRegion, wl_region, ());
ignore!(WlBuffer, wl_buffer, ());
ignore!(WlCallback, wl_callback, ());
ignore!(XdgToplevel, xdg_toplevel, ());
ignore!(XdgPopup, xdg_popup, ());
ignore!(XdgPositioner, xdg_positioner, ());
ignore!(Feedback, zwp_linux_dmabuf_feedback_v1, ());

impl GlobalDispatch<WlShm, ()> for Screen {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        new: New<WlShm>,
        _: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        let shm = init.init(new, ());
        shm.format(wl_shm::Format::Argb8888);
        shm.format(wl_shm::Format::Xrgb8888);
    }
}
impl Dispatch<WlShm, ()> for Screen {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlShm,
        request: wl_shm::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let wl_shm::Request::CreatePool { id, .. } = request {
            init.init(id, ());
        }
    }
}
impl Dispatch<WlShmPool, ()> for Screen {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlShmPool,
        request: wl_shm_pool::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let wl_shm_pool::Request::CreateBuffer { id, .. } = request {
            init.init(id, ());
        }
    }
}

impl Dispatch<WlCompositor, ()> for Screen {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlCompositor,
        request: wl_compositor::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_compositor::Request::CreateSurface { id } => {
                init.init(id, Picture::default());
            }
            wl_compositor::Request::CreateRegion { id } => {
                init.init(id, ());
            }
            _ => (),
        }
    }
}
impl Dispatch<WlSurface, Picture> for Screen {
    fn request(
        screen: &mut Self,
        _: &Client,
        _: &WlSurface,
        request: wl_surface::Request,
        picture: &Picture,
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        let mut surface = picture.lock().expect("one thread");
        match request {
            wl_surface::Request::Attach { buffer, .. } => surface.attached = Some(buffer),
            wl_surface::Request::Frame { callback } => {
                let callback = init.init(callback, ());
                surface.callbacks.push(callback);
            }
            wl_surface::Request::Commit => surface.commit(&mut screen.pace),
            _ => (),
        }
    }
    fn destroyed(_: &mut Self, _: ClientId, _: &WlSurface, picture: &Picture) {
        if let Some(shown) = picture.lock().expect("one thread").shown.take() {
            shown.release();
        }
    }
}

impl Dispatch<XdgWmBase, ()> for Screen {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &XdgWmBase,
        request: xdg_wm_base::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            xdg_wm_base::Request::GetXdgSurface { id, surface } => {
                init.init(id, surface);
            }
            xdg_wm_base::Request::CreatePositioner { id } => {
                init.init(id, ());
            }
            _ => (),
        }
    }
}
impl Dispatch<XdgSurface, WlSurface> for Screen {
    fn request(
        _: &mut Self,
        _: &Client,
        window: &XdgSurface,
        request: xdg_surface::Request,
        surface: &WlSurface,
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            xdg_surface::Request::GetToplevel { id } => {
                let toplevel = init.init(id, ());
                if let Some(picture) = surface.data::<Picture>() {
                    let mut picture = picture.lock().expect("one thread");
                    picture.window = Some((window.clone(), toplevel));
                    picture.configured = false;
                }
            }
            xdg_surface::Request::GetPopup { id, .. } => {
                init.init(id, ());
            }
            _ => (),
        }
    }
}

impl Dispatch<Dmabuf, ()> for Screen {
    fn request(
        screen: &mut Self,
        _: &Client,
        _: &Dmabuf,
        request: zwp_linux_dmabuf_v1::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwp_linux_dmabuf_v1::Request::CreateParams { params_id } => {
                init.init(params_id, ());
            }
            zwp_linux_dmabuf_v1::Request::GetDefaultFeedback { id }
            | zwp_linux_dmabuf_v1::Request::GetSurfaceFeedback { id, .. } => {
                let feedback = init.init(id, ());
                screen.describe(&feedback);
            }
            _ => (),
        }
    }
}
impl Dispatch<Params, ()> for Screen {
    fn request(
        _: &mut Self,
        client: &Client,
        params: &Params,
        request: zwp_linux_buffer_params_v1::Request,
        _: &(),
        handle: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            // The memory stays the X server's. Its descriptors close here.
            zwp_linux_buffer_params_v1::Request::CreateImmed { buffer_id, .. } => {
                init.init(buffer_id, ());
            }
            zwp_linux_buffer_params_v1::Request::Create { .. } => {
                match client.create_resource::<WlBuffer, (), Self>(handle, 1, ()) {
                    Ok(buffer) => params.created(&buffer),
                    Err(_) => params.failed(),
                }
            }
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests;
