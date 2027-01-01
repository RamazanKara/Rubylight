//! One overlay surface on the verified local output. It reserves no work area
//! or keyboard focus. Only the End rectangle receives pointer events.
use anyhow::{Context, Result, ensure};
use desktop::wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_callback::{self, WlCallback},
        wl_compositor::WlCompositor,
        wl_output::WlOutput,
        wl_pointer::{self, WlPointer},
        wl_region::WlRegion,
        wl_registry::{self, WlRegistry},
        wl_seat::{self, WlSeat},
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};
use desktop::wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self as layer, Anchor, ZwlrLayerSurfaceV1},
};
use rubylight_linux_desktop as desktop;
use std::os::{fd::AsFd, unix::fs::FileExt};

#[derive(Default)]
struct State {
    configured: bool,
    presented: bool,
    closed: bool,
    pointer: Option<WlPointer>,
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        s: &mut Self,
        _: &WlRegistry,
        e: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(e, wl_registry::Event::GlobalRemove { .. }) {
            s.closed = true;
        }
    }
}

impl Dispatch<WlPointer, ()> for State {
    fn event(
        s: &mut Self,
        _: &WlPointer,
        e: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(
            e,
            wl_pointer::Event::Button {
                state: WEnum::Value(wl_pointer::ButtonState::Pressed),
                ..
            }
        ) {
            s.closed = true;
        }
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        s: &mut Self,
        seat: &WlSeat,
        e: wl_seat::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = e
        {
            if caps.contains(wl_seat::Capability::Pointer) {
                s.pointer.get_or_insert_with(|| seat.get_pointer(q, ()));
            } else {
                s.closed = true;
            }
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for State {
    fn event(
        s: &mut Self,
        role: &ZwlrLayerSurfaceV1,
        e: layer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            layer::Event::Configure { serial, .. } => {
                role.ack_configure(serial);
                s.closed |= s.configured;
                s.configured = true;
            }
            layer::Event::Closed => s.closed = true,
            _ => {}
        }
    }
}

impl Dispatch<WlCallback, ()> for State {
    fn event(
        s: &mut Self,
        _: &WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        s.presented = true;
    }
}

delegate_noop!(State:ignore WlBuffer);
delegate_noop!(State:ignore WlCompositor);
delegate_noop!(State:ignore WlOutput);
delegate_noop!(State:ignore WlRegion);
delegate_noop!(State:ignore WlShm);
delegate_noop!(State:ignore WlShmPool);
delegate_noop!(State:ignore WlSurface);
delegate_noop!(State:ignore ZwlrLayerShellV1);

pub(super) struct Surface {
    queue: EventQueue<State>,
    state: State,
    surface: WlSurface,
    last_frame: std::time::Instant,
}

impl Surface {
    pub(super) fn open(
        global: u32,
        width: u32,
        height: u32,
        button: u32,
        pixels: &[u8],
    ) -> Result<Self> {
        let c = desktop::connect()?;
        let (globals, mut queue) = registry_queue_init::<State>(&c)?;
        let q = queue.handle();
        let mut state = State::default();
        ensure!(
            globals
                .contents()
                .clone_list()
                .iter()
                .any(|g| g.name == global && g.interface == "wl_output"),
            "monitor disappeared"
        );
        let output: WlOutput = globals.registry().bind(global, 1, &q, ());
        let compositor: WlCompositor = globals.bind(&q, 1..=4, ())?;
        let shell: ZwlrLayerShellV1 = globals
            .bind(&q, 1..=4, ())
            .context("cannot show the notice above other windows")?;
        let _: WlSeat = globals.bind(&q, 1..=5, ())?;
        let shm: WlShm = globals.bind(&q, 1..=1, ())?;
        let surface = compositor.create_surface(&q, ());
        let role = shell.get_layer_surface(
            &surface,
            Some(&output),
            Layer::Overlay,
            "rubylight-access".into(),
            &q,
            (),
        );
        role.set_size(width, height);
        role.set_anchor(Anchor::Top | Anchor::Right);
        role.set_margin(12, 12, 0, 0);
        role.set_exclusive_zone(-1);
        let input = compositor.create_region(&q, ());
        input.add(button as i32, 0, (width - button) as i32, height as i32);
        surface.set_input_region(Some(&input));
        surface.commit();
        queue.roundtrip(&mut state)?;
        ensure!(
            state.configured && !state.closed && state.pointer.is_some(),
            "cannot supervise this desktop"
        );
        let fd = rustix::fs::memfd_create("rubylight-access", rustix::fs::MemfdFlags::CLOEXEC)?;
        let file = std::fs::File::from(fd);
        file.write_all_at(pixels, 0)?;
        let pool = shm.create_pool(file.as_fd(), i32::try_from(pixels.len())?, &q, ());
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            4 * width as i32,
            wl_shm::Format::Xrgb8888,
            &q,
            (),
        );
        pool.destroy();
        surface.attach(Some(&buffer), 0, 0);
        surface.damage(0, 0, width as i32, height as i32);
        surface.frame(&q, ());
        surface.commit();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while !state.presented && !state.closed && std::time::Instant::now() < until {
            queue.roundtrip(&mut state)?;
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        ensure!(
            state.presented && !state.closed,
            "the notice did not appear"
        );
        Ok(Self {
            queue,
            state,
            surface,
            last_frame: std::time::Instant::now(),
        })
    }

    pub(super) fn visible(&mut self) -> bool {
        if self.last_frame.elapsed() > std::time::Duration::from_secs(1) {
            return false;
        }
        if self.state.presented {
            self.last_frame = std::time::Instant::now();
            self.state.presented = false;
            self.surface.frame(&self.queue.handle(), ());
            self.surface.commit();
        }
        self.queue.roundtrip(&mut self.state).is_ok() && !self.state.closed
    }
}
