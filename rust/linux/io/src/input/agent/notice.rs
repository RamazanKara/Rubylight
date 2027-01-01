//! Use native windows on each desktop. Xwayland cannot stay above native surfaces.
use super::{Target, check_desktop};
use anyhow::{Result, ensure};
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        shape::{ConnectionExt as _, SK, SO},
        xproto::*,
    },
    rust_connection::RustConnection,
};

pub struct Notice {
    surface: Surface,
    target: Target,
    private: Box<dyn Fn() -> bool>,
    checked: std::time::Instant,
}

enum Surface {
    X11(Box<RustConnection>, Window),
    Wayland(Box<super::wayland_notice::Surface>),
}

impl Notice {
    pub fn open(
        target: Target,
        width: u32,
        height: u32,
        button: u32,
        pixels: &[u8],
        private: impl Fn() -> bool + 'static,
    ) -> Result<Self> {
        check_desktop()?;
        ensure!(
            button < width
                && width < 2048
                && height < 1024
                && pixels.len() == (width * height * 4) as usize,
            "invalid notice size"
        );
        ensure!(
            target.monitor.width > width + 24 && target.monitor.height > height + 24,
            "no room for notice"
        );
        if rubylight_linux_desktop::is_wayland() {
            let surface =
                super::wayland_notice::Surface::open(target.global, width, height, button, pixels)?;
            ensure!(private(), "cannot verify the notice");
            return Ok(Self {
                surface: Surface::Wayland(Box::new(surface)),
                target,
                private: Box::new(private),
                checked: std::time::Instant::now(),
            });
        }
        let login = crate::process::login_session()?;
        ensure!(
            login.get_property::<String>("Type")? == "x11",
            "a native X11 session is required"
        );
        let (c, index) = rubylight_linux_desktop::x11::connect()?;
        let screen = &c.setup().roots[index];
        ensure!(
            screen.root_depth == 24 && c.setup().image_byte_order == ImageOrder::LSB_FIRST,
            "unsupported window format"
        );
        let id = c.generate_id()?;
        let gc = c.generate_id()?;
        let rect = target.monitor;
        ensure!(
            rect.width > width + 24 && rect.height > height + 24,
            "no room for notice"
        );
        let x = i16::try_from(rect.left + (rect.width - width - 12) as i32)?;
        let y = i16::try_from(rect.top + 12)?;
        let (width, height) = (u16::try_from(width)?, u16::try_from(height)?);
        c.create_window(
            screen.root_depth,
            id,
            screen.root,
            x,
            y,
            width,
            height,
            0,
            WindowClass::INPUT_OUTPUT,
            screen.root_visual,
            &CreateWindowAux::new().override_redirect(1).event_mask(
                EventMask::BUTTON_PRESS
                    | EventMask::VISIBILITY_CHANGE
                    | EventMask::STRUCTURE_NOTIFY
                    | EventMask::EXPOSURE,
            ),
        )?
        .check()?;
        c.create_gc(gc, id, &CreateGCAux::new())?.check()?;
        c.shape_rectangles(
            SO::SET,
            SK::INPUT,
            ClipOrdering::UNSORTED,
            id,
            0,
            0,
            &[Rectangle {
                x: button.try_into()?,
                y: 0,
                width: width - button as u16,
                height,
            }],
        )?
        .check()?;
        c.map_window(id)?.check()?;
        c.configure_window(id, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?
            .check()?;
        c.put_image(
            ImageFormat::Z_PIXMAP,
            id,
            gc,
            width,
            height,
            0,
            0,
            0,
            24,
            pixels,
        )?
        .check()?;
        ensure!(
            c.get_window_attributes(id)?.reply()?.map_state == MapState::VIEWABLE && private(),
            "cannot verify the notice"
        );
        let mut seen = false;
        while let Some(event) = c.poll_for_event()? {
            match event {
                Event::VisibilityNotify(event) => seen = event.state == Visibility::UNOBSCURED,
                Event::ButtonPress(_) | Event::UnmapNotify(_) | Event::DestroyNotify(_) => {
                    anyhow::bail!("notice lost")
                }
                _ => {}
            }
        }
        ensure!(seen, "the notice is obscured");
        Ok(Self {
            surface: Surface::X11(Box::new(c), id),
            target,
            private: Box::new(private),
            checked: std::time::Instant::now(),
        })
    }

    pub fn visible(&mut self) -> bool {
        if !(self.private)() {
            return false;
        }
        if self.checked.elapsed() >= std::time::Duration::from_millis(400) {
            self.checked = std::time::Instant::now();
            if check_desktop().is_err()
                || Target::find(&self.target.name).ok().as_ref() != Some(&self.target)
            {
                return false;
            }
        }
        let (connection, id) = match &mut self.surface {
            Surface::Wayland(s) => return s.visible(),
            Surface::X11(c, id) => (c, *id),
        };
        loop {
            match connection.poll_for_event() {
                Ok(None) => return true,
                Ok(Some(Event::VisibilityNotify(event)))
                    if event.state == Visibility::UNOBSCURED => {}
                Ok(Some(Event::ConfigureNotify(event))) if event.window != id => {}
                _ => return false,
            }
        }
    }
}
