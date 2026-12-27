//! A client like Xwayland on the other end of the socket, without a graphics card.
use super::*;
use wayland_client::{
    Connection, EventQueue, Proxy, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer as c_buffer, wl_callback as c_callback, wl_compositor as c_compositor,
        wl_registry as c_registry, wl_shm as c_shm, wl_shm_pool as c_pool, wl_surface as c_surface,
    },
};
use wayland_protocols::{
    wp::linux_dmabuf::zv1::client::{
        zwp_linux_dmabuf_feedback_v1 as c_feedback, zwp_linux_dmabuf_v1 as c_dmabuf,
    },
    xdg::shell::client::{
        xdg_surface as c_window, xdg_toplevel as c_toplevel, xdg_wm_base as c_base,
    },
};

#[derive(Default)]
struct Seen {
    configured: u32,
    frames: Vec<Instant>,
    released: Vec<u32>,
    device: Vec<u8>,
    formats: usize,
}
impl wayland_client::Dispatch<c_registry::WlRegistry, GlobalListContents> for Seen {
    fn event(
        _: &mut Self,
        _: &c_registry::WlRegistry,
        _: c_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
macro_rules! on {
    ($kind:ty, $event:ty, |$seen:ident, $proxy:ident, $what:ident| $do:expr) => {
        impl wayland_client::Dispatch<$kind, ()> for Seen {
            fn event(
                $seen: &mut Self,
                $proxy: &$kind,
                $what: $event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                $do
            }
        }
    };
}
on!(
    c_window::XdgSurface,
    c_window::Event,
    |seen, window, event| {
        if let c_window::Event::Configure { serial } = event {
            window.ack_configure(serial);
            seen.configured += 1;
        }
    }
);
on!(
    c_callback::WlCallback,
    c_callback::Event,
    |seen, _callback, _event| {
        seen.frames.push(Instant::now());
    }
);
on!(
    c_buffer::WlBuffer,
    c_buffer::Event,
    |seen, buffer, _event| {
        seen.released.push(buffer.id().protocol_id());
    }
);
on!(
    c_feedback::ZwpLinuxDmabufFeedbackV1,
    c_feedback::Event,
    |seen, _feedback, event| match event {
        c_feedback::Event::MainDevice { device } => seen.device = device,
        c_feedback::Event::TrancheFormats { indices } => seen.formats = indices.len() / 2,
        _ => (),
    }
);
delegate_noop!(Seen: c_compositor::WlCompositor);
delegate_noop!(Seen: c_pool::WlShmPool);
delegate_noop!(Seen: ignore c_shm::WlShm);
delegate_noop!(Seen: ignore c_surface::WlSurface);
delegate_noop!(Seen: ignore c_base::XdgWmBase);
delegate_noop!(Seen: ignore c_toplevel::XdgToplevel);
delegate_noop!(Seen: ignore c_dmabuf::ZwpLinuxDmabufV1);

/// The compositor on a thread, as [`serve`] runs it but for the card.
fn start(fps: u32) -> UnixStream {
    let (ours, theirs) = UnixStream::pair().unwrap();
    std::thread::spawn(move || {
        let mut display = Display::<Screen>::new().unwrap();
        let mut handle = display.handle();
        handle.create_global::<Screen, WlCompositor, ()>(5, ());
        handle.create_global::<Screen, WlShm, ()>(1, ());
        handle.create_global::<Screen, XdgWmBase, ()>(2, ());
        handle.create_global::<Screen, Dmabuf, ()>(DMABUF_VERSION, ());
        let card = File::open("/dev/null").unwrap();
        let screen = Screen::new(&card, &[(1, 2), (3, 4), (5, 6)], fps).unwrap();
        run(&mut display, &mut handle, theirs, screen)
    });
    ours
}

struct Desktop {
    connection: Connection,
    queue: EventQueue<Seen>,
    seen: Seen,
    surface: c_surface::WlSurface,
    buffers: [c_buffer::WlBuffer; 2],
}
impl Desktop {
    fn open(fps: u32) -> Self {
        let connection = Connection::from_socket(start(fps)).unwrap();
        let (globals, mut queue) = registry_queue_init::<Seen>(&connection).unwrap();
        let qh = queue.handle();
        let compositor: c_compositor::WlCompositor = globals.bind(&qh, 4..=5, ()).unwrap();
        let shm: c_shm::WlShm = globals.bind(&qh, 1..=1, ()).unwrap();
        let base: c_base::XdgWmBase = globals.bind(&qh, 1..=2, ()).unwrap();
        let dmabuf: c_dmabuf::ZwpLinuxDmabufV1 = globals.bind(&qh, 4..=4, ()).unwrap();
        dmabuf.get_default_feedback(&qh, ());
        let surface = compositor.create_surface(&qh, ());
        base.get_xdg_surface(&surface, &qh, ())
            .get_toplevel(&qh, ());
        surface.commit();
        let memory = tempfile::tempfile().unwrap();
        memory.set_len(4096).unwrap();
        let pool = shm.create_pool(memory.as_fd(), 4096, &qh, ());
        let buffers =
            [0, 1].map(|_| pool.create_buffer(0, 16, 16, 64, c_shm::Format::Xrgb8888, &qh, ()));
        let mut seen = Seen::default();
        queue.roundtrip(&mut seen).unwrap();
        Self {
            connection,
            queue,
            seen,
            surface,
            buffers,
        }
    }
    fn show(&mut self, buffer: usize) {
        self.surface.frame(&self.queue.handle(), ());
        self.surface.attach(Some(&self.buffers[buffer]), 0, 0);
        self.surface.commit();
        self.queue.roundtrip(&mut self.seen).unwrap();
    }
}

#[test]
fn a_desktop_gets_its_card_its_window_and_its_buffers_back() {
    let mut desktop = Desktop::open(60);
    assert_eq!(desktop.seen.configured, 1);
    assert_eq!(desktop.seen.formats, 3);
    let null = std::fs::metadata("/dev/null").unwrap().rdev();
    assert_eq!(desktop.seen.device, null.to_ne_bytes());

    let [first, second] = desktop.buffers.each_ref().map(|b| b.id().protocol_id());
    desktop.show(0);
    assert!(desktop.seen.released.is_empty(), "it is being shown");
    desktop.show(0);
    assert!(desktop.seen.released.is_empty(), "the same one again");
    desktop.show(1);
    assert_eq!(desktop.seen.released, [first]);
    desktop.show(0);
    assert_eq!(desktop.seen.released, [first, second]);
    // Nobody asked for more than one window, and nothing went wrong on the way.
    assert_eq!(desktop.seen.configured, 1);
    assert!(desktop.connection.protocol_error().is_none());
}

#[test]
fn pictures_are_asked_for_at_the_streams_rate() {
    let mut desktop = Desktop::open(50);
    let began = Instant::now();
    for picture in 0..10 {
        desktop.show(picture % 2);
        while desktop.seen.frames.len() <= picture {
            desktop.queue.blocking_dispatch(&mut desktop.seen).unwrap();
        }
    }
    // The first one at once, and nine periods of 20 ms after it. A busy PC may need longer.
    assert!(began.elapsed() >= Duration::from_millis(9 * 20 - 5));
}

#[test]
fn a_late_picture_does_not_move_the_ones_after_it() {
    let start = Instant::now();
    let ms = Duration::from_millis;
    assert_eq!(following(start, start + ms(3), ms(10)), start + ms(10));
    // After a pause the next one counts from now.
    assert_eq!(following(start, start + ms(35), ms(10)), start + ms(45));
}

#[test]
fn the_table_has_sixteen_bytes_for_each_layout() {
    let bytes = table(&[(0x3432_5258, 0), (7, 0x0102_0304_0506_0708)]);
    assert_eq!(bytes.len(), 32);
    assert_eq!(bytes[..4], 0x3432_5258u32.to_ne_bytes());
    assert_eq!(bytes[20..24], [0; 4], "padding");
    assert_eq!(bytes[24..], 0x0102_0304_0506_0708u64.to_ne_bytes());
}
