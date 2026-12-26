//! Native X11 capture. A window stream reads only a pinned Composite pixmap.
//! Work's pictures stay on the graphics card where its X server draws there.
mod buffer;
mod cursor;

use anyhow::{Context, Result, ensure};
pub(super) use buffer::Frame;
use buffer::{Buffer, Card};
use cursor::Cursor;
use rubylight_linux_desktop::{
    self as desktop,
    windows::x11_owner,
    x11::{PrivateDisplay, root_connection},
    x11rb::{
        self,
        connection::Connection,
        protocol::{
            Event,
            composite::{ConnectionExt as _, Redirect},
            damage::{ConnectionExt as _, ReportLevel},
            randr::{self, ConnectionExt as _},
            shm::ConnectionExt as _,
            xproto::{
                ChangeWindowAttributesAux, ConnectionExt as _, EventMask, MapState, Rectangle,
            },
        },
        rust_connection::RustConnection,
    },
};
use rubylight_linux_wlcapture::Error;
use rustix::{
    event::{PollFd, PollFlags, poll},
    time::{
        Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, timerfd_create,
        timerfd_settime,
    },
};
use std::{
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

// As on Wayland, allow for the encoder's pictures, a repeat, the latest and a copy in flight.
// Most streams use only two or three mappings, allocated on demand.
const BUFFERS: usize = 6;

struct Target {
    window: u32,
    drawable: u32,
    fixed_position: Option<(i16, i16)>,
    rect: Rectangle,
    /// Whether the screen shows more than this output, such as a second monitor.
    part: bool,
    fourcc: u32,
}

impl Target {
    fn output(c: &RustConnection, root: u32, name: &str) -> Result<Self> {
        c.randr_select_input(
            root,
            randr::NotifyMask::SCREEN_CHANGE
                | randr::NotifyMask::CRTC_CHANGE
                | randr::NotifyMask::OUTPUT_CHANGE,
        )?
        .check()?;
        let outputs = desktop::x11_outputs(c, root)?;
        let output = if name.is_empty() {
            outputs
                .iter()
                .find(|o| o.primary)
                .or_else(|| outputs.first())
        } else {
            outputs.iter().find(|o| o.name == name)
        }
        .context("the requested X11 output is unavailable")?;
        let r = output.rect;
        let rect = Rectangle {
            x: r.left.try_into()?,
            y: r.top.try_into()?,
            width: (r.right - r.left).try_into()?,
            height: (r.bottom - r.top).try_into()?,
        };
        let visual = c.get_window_attributes(root)?.reply()?.visual;
        let screen = c.get_geometry(root)?.reply()?;
        Ok(Self {
            window: root,
            drawable: root,
            fixed_position: None,
            rect,
            part: (screen.width, screen.height) != (rect.width, rect.height),
            fourcc: buffer::format(c, visual)?,
        })
    }

    fn window(c: &RustConnection, root: u32, window: u32, pid: u32, fixed: bool) -> Result<Self> {
        ensure!(
            window != root && x11_owner(c, window)? == pid,
            "X11 window owner changed"
        );
        let v = c.composite_query_version(0, 4)?.reply()?;
        ensure!(
            (v.major_version, v.minor_version) >= (0, 2),
            "window capture requires XComposite 0.2"
        );
        let attrs = c.get_window_attributes(window)?.reply()?;
        ensure!(
            attrs.map_state == MapState::VIEWABLE,
            "the X11 window is not visible"
        );
        let fourcc = buffer::format(c, attrs.visual)?;
        // Automatic redirection leaves normal presentation and the desktop compositor alone.
        c.composite_redirect_window(window, Redirect::AUTOMATIC)?
            .check()?;
        let drawable = c.generate_id()?;
        c.composite_name_window_pixmap(window, drawable)?.check()?;
        let g = c.get_geometry(window)?.reply()?;
        ensure!(
            g.root == root && x11_owner(c, window)? == pid,
            "X11 window owner changed"
        );
        // Named pixmaps include the window's border, which isn't part of the client area.
        let border = i16::try_from(g.border_width)?;
        let rect = Rectangle {
            x: border,
            y: border,
            width: g.width,
            height: g.height,
        };
        Ok(Self {
            window,
            drawable,
            fixed_position: fixed.then_some((g.x, g.y)),
            rect,
            part: false,
            fourcc,
        })
    }

    fn is_window(&self) -> bool {
        self.window != self.drawable
    }

    /// Asks for one report until the damage is taken. For a part of the screen there is another
    /// whenever the box around all that changed grows, so one that reaches the part is not missed.
    fn watch(&self, c: &RustConnection) -> Result<u32> {
        let level = if self.part {
            ReportLevel::BOUNDING_BOX
        } else {
            ReportLevel::NON_EMPTY
        };
        let damage = c.generate_id()?;
        c.damage_create(damage, self.window, level)?.check()?;
        Ok(damage)
    }

    /// Whether what changed can be seen here. The server is not asked for more than its box: that
    /// would cost every picture a round trip.
    fn shows(&self, changed: Rectangle) -> bool {
        let meet = |a: i16, a_size: u16, b: i16, b_size: u16| {
            i32::from(a) < i32::from(b) + i32::from(b_size)
                && i32::from(b) < i32::from(a) + i32::from(a_size)
        };
        let r = self.rect;
        !self.part
            || meet(r.x, r.width, changed.x, changed.width)
                && meet(r.y, r.height, changed.y, changed.height)
    }
}

pub(super) struct Capture {
    connection: RustConnection,
    target: Target,
    cursor: Option<Cursor>,
    damage: u32,
    dirty: bool,
    buffers: Vec<Arc<Buffer>>,
    card: Option<Card>,
    period: Duration,
    due: Instant,
    timer: OwnedFd,
}

impl Capture {
    pub fn open(
        output: &str,
        target: Option<(u64, u32)>,
        cursor: bool,
        refresh_mhz: u32,
    ) -> Result<Self> {
        Self::open_on(None, output, target, cursor, refresh_mhz)
    }

    pub(super) fn private(display: &PrivateDisplay, target: Option<(u64, u32)>) -> Result<Self> {
        Self::open_on(Some(display), display.name(), target, false, 0)
    }
    pub(super) fn on_card(&self) -> bool {
        self.card.is_some()
    }
    pub(super) fn leave_card(&mut self) {
        self.card = None;
        // Pictures on their way to an encoder keep their memory. The X server lets go of it.
        for buffer in self.buffers.drain(..) {
            buffer.forget(&self.connection);
        }
        self.dirty = true;
    }
    /// Pictures stay on the graphics card with the render node `node`, where the encoder reads them.
    pub(super) fn stay_on(&mut self, node: &Path) -> Result<()> {
        let c = &self.connection;
        self.card = Some(Card::open(c, &self.target, node)?);
        Ok(())
    }

    fn open_on(
        private: Option<&PrivateDisplay>,
        output: &str,
        target: Option<(u64, u32)>,
        cursor: bool,
        refresh_mhz: u32,
    ) -> Result<Self> {
        let (c, root) = private.map_or_else(root_connection, PrivateDisplay::connect)?;
        let shm = c.shm_query_version()?.reply()?;
        ensure!(
            (shm.major_version, shm.minor_version) >= (1, 2),
            "X11 capture requires MIT-SHM 1.2"
        );
        c.damage_query_version(1, 1)?.reply()?;
        let window = target.map_or(Ok(root), |(id, _)| u32::try_from(id))?;
        let mut mask = EventMask::STRUCTURE_NOTIFY;
        if cursor {
            mask |= EventMask::ENTER_WINDOW | EventMask::LEAVE_WINDOW | EventMask::POINTER_MOTION;
        }
        c.change_window_attributes(window, &ChangeWindowAttributesAux::new().event_mask(mask))?
            .check()?;
        let target = match target {
            Some((_, pid)) => Target::window(&c, root, window, pid, private.is_some())?,
            None => Target::output(&c, root, output)?,
        };
        let damage = target.watch(&c)?;
        let cursor = cursor.then(|| Cursor::open(&c, root, window)).transpose()?;
        let timer = timerfd_create(TimerfdClockId::Monotonic, TimerfdFlags::CLOEXEC)?;
        let rate = if refresh_mhz == 0 {
            60_000
        } else {
            refresh_mhz.clamp(1_000, 1_000_000)
        };
        Ok(Self {
            connection: c,
            target,
            cursor,
            damage,
            dirty: true,
            buffers: Vec::new(),
            card: None,
            period: Duration::from_nanos(1_000_000_000_000 / u64::from(rate)),
            due: Instant::now(),
            timer,
        })
    }

    // Idle desktops sleep on damage or cursor events. Once dirty, coalesce events until the
    // next presentation slot without blocking the host's interruptible wait.
    pub fn poll_fd(&self) -> BorrowedFd<'_> {
        if self.dirty {
            self.timer.as_fd()
        } else {
            self.connection.stream().as_fd()
        }
    }

    pub(super) fn size(&self) -> (u32, u32) {
        (
            self.target.rect.width.into(),
            self.target.rect.height.into(),
        )
    }

    /// A private Work feed is paced by its receiver. If damage has already
    /// been read from X, the notification can be sent as soon as its pipe drains.
    pub(super) fn damage_fd(&self) -> Option<BorrowedFd<'_>> {
        (!self.dirty).then(|| self.connection.stream().as_fd())
    }

    pub(super) fn arrived(&mut self) -> Result<bool, Error> {
        self.events()?;
        Ok(self.dirty)
    }

    /// Take a fresh XShm snapshot on the original connection even for a motionless app.
    pub(super) fn refresh(&mut self) {
        self.dirty = true;
    }

    pub(super) fn events(&mut self) -> Result<(), Error> {
        while let Some(event) = self.connection.poll_for_event().map_err(lost)? {
            match event {
                Event::DamageNotify(e) => self.dirty |= self.target.shows(e.area),
                Event::DestroyNotify(_) | Event::UnmapNotify(_) => return Err(Error::OutputGone),
                Event::RandrNotify(_) | Event::RandrScreenChangeNotify(_) => {
                    return Err(Error::Changed);
                }
                Event::GravityNotify(_) | Event::ReparentNotify(_)
                    if self.target.fixed_position.is_some() =>
                {
                    return Err(Error::Changed);
                }
                Event::ConfigureNotify(e) if self.target.is_window() => {
                    let r = self.target.rect;
                    if (e.width, e.height, e.border_width) != (r.width, r.height, r.x as u16)
                        || self.target.fixed_position.is_some_and(|p| p != (e.x, e.y))
                    {
                        return Err(Error::Changed);
                    }
                    if let Some(cursor) = &mut self.cursor {
                        self.dirty |= cursor.event(&event);
                    }
                }
                Event::Error(e) => return Err(lost(format!("{e:?}"))),
                event => {
                    if let Some(cursor) = &mut self.cursor {
                        self.dirty |= cursor.event(&event);
                    }
                }
            }
        }
        Ok(())
    }

    pub fn next(&mut self, deadline: Option<Instant>) -> Result<Option<Frame>, Error> {
        loop {
            self.events()?;
            let now = Instant::now();
            if self.dirty {
                if now >= self.due {
                    if let Some(frame) = self
                        .take_dirty()
                        .map_err(|e| Error::Buffer(format!("{e:#}")))?
                    {
                        self.due += self.period;
                        if self.due <= now {
                            self.due = now + self.period;
                        }
                        return Ok(Some(frame));
                    }
                    // All slots are in use. Drop the intermediate pictures, not their storage.
                    self.due = now + self.period;
                }
                let delay = self
                    .due
                    .saturating_duration_since(Instant::now())
                    .max(Duration::from_nanos(1));
                timerfd_settime(
                    &self.timer,
                    TimerfdTimerFlags::empty(),
                    &Itimerspec {
                        it_interval: Default::default(),
                        it_value: delay.try_into().map_err(lost)?,
                    },
                )
                .map_err(lost)?;
            }
            let remaining = deadline.map(|end| end.saturating_duration_since(Instant::now()));
            if remaining == Some(Duration::ZERO) {
                return Ok(None);
            }
            let timeout = remaining.map(TryInto::try_into).transpose().map_err(lost)?;
            let mut fd = [PollFd::from_borrowed_fd(self.poll_fd(), PollFlags::IN)];
            match poll(&mut fd, timeout.as_ref()) {
                Ok(0) => return Ok(None),
                Ok(_) | Err(rustix::io::Errno::INTR) => (),
                Err(error) => return Err(lost(error)),
            }
        }
    }

    /// Workstation's scheduler already paces the pictures and calls events() before each
    /// acquisition. Read the newest pixels without a second timer or refresh-rate limit.
    pub(super) fn take_dirty(&mut self) -> Result<Option<Frame>> {
        if !self.dirty {
            return Ok(None);
        }
        let c = &self.connection;
        let slot = if let Some(i) = self.buffers.iter().position(|b| Arc::strong_count(b) == 1) {
            &mut self.buffers[i]
        } else {
            if self.buffers.len() == BUFFERS {
                return Ok(None);
            }
            match Buffer::new(c, &self.target, self.card.as_mut()) {
                Ok(Some(buffer)) => self.buffers.push(Arc::new(buffer)),
                Ok(None) => return Ok(None),
                // A game may have filled the card's memory. The ones there are go on.
                Err(error) if self.card.is_some() && !self.buffers.is_empty() => {
                    tracing::debug!("no more memory for Work's pictures: {error:#}");
                    return Ok(None);
                }
                Err(error) => return Err(error),
            }
            self.buffers.last_mut().unwrap()
        };
        // Rearm damage before the copy. A redraw during readback will wake the next wait.
        c.damage_subtract(self.damage, x11rb::NONE, x11rb::NONE)?;
        let frame = Buffer::snapshot(slot, c, &self.target, self.cursor.as_mut())?;
        self.dirty = false;
        Ok(Some(frame))
    }
}

fn lost(error: impl std::fmt::Display) -> Error {
    Error::Lost(error.to_string())
}

#[cfg(test)]
mod tests;
