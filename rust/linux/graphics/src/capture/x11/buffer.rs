//! The X server copies a picture straight into a reusable frame: through XShm, or on the graphics
//! card into memory the encoder reads too. Only the producer has a writable view.
use super::{Connection, Cursor, Result, RustConnection, Target, ensure, x11rb};
use anyhow::{Context, bail};
use rubylight_linux_convert::{XBGR8888, XBGR2101010, XRGB8888, XRGB2101010};
use rubylight_linux_wlcapture::{Exported, Gbm, PlaneLayout, readable};
use std::{
    fs::File,
    os::fd::{AsRawFd, OwnedFd},
    path::Path,
    ptr::NonNull,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use x11rb::{
    connection::RequestConnection,
    protocol::{
        dri3::{self, ConnectionExt as _},
        shm::ConnectionExt as _,
        xproto::{
            ConnectionExt as _, CreateGCAux, ImageFormat, ImageOrder, SubwindowMode, VisualClass,
        },
    },
};

pub(super) fn format(c: &RustConnection, visual: u32) -> Result<u32> {
    let setup = c.setup();
    let (depth, v) = setup
        .roots
        .iter()
        .flat_map(|s| &s.allowed_depths)
        .find_map(|d| {
            d.visuals
                .iter()
                .find(|v| v.visual_id == visual)
                .map(|v| (d.depth, v))
        })
        .context("missing X11 visual")?;
    ensure!(
        v.class == VisualClass::TRUE_COLOR
            && setup.image_byte_order == ImageOrder::LSB_FIRST
            && setup
                .pixmap_formats
                .iter()
                .any(|f| f.depth == depth && f.bits_per_pixel == 32),
        "X11 capture requires a 32-bit TrueColor pixel layout"
    );
    Ok(match (v.red_mask, v.green_mask, v.blue_mask) {
        (0xff0000, 0xff00, 0xff) => XRGB8888,
        (0xff, 0xff00, 0xff0000) => XBGR8888,
        (0x3ff00000, 0xffc00, 0x3ff) => XRGB2101010,
        (0x3ff, 0xffc00, 0x3ff00000) => XBGR2101010,
        _ => bail!("unsupported X11 color masks"),
    })
}

/// Hands out memory of the graphics card. All calls of the driver for it are on a thread of their own,
/// as it may hang while whoever captures has other work to do.
struct Supply<T = Exported> {
    ask: mpsc::Sender<()>,
    made: mpsc::Receiver<Result<T>>,
    asked: Option<Instant>,
    limit: Duration,
}
impl<T: Send + 'static> Supply<T> {
    fn new(mut make: impl FnMut() -> Result<T> + Send + 'static) -> Result<Self> {
        let (ask, wanted) = mpsc::channel();
        let (done, made) = mpsc::channel();
        std::thread::Builder::new()
            .name("work-memory".into())
            .spawn(
                move || {
                    while wanted.recv().is_ok() && done.send(make()).is_ok() {}
                },
            )?;
        Ok(Self {
            ask,
            made,
            asked: None,
            // The card is awake, as the X server draws on it.
            limit: Duration::from_secs(3),
        })
    }
    /// None while the driver is still at it. It gives up once that takes too long.
    fn next(&mut self) -> Result<Option<T>> {
        let asked = match self.asked {
            Some(asked) => asked,
            None => {
                self.ask.send(())?;
                *self.asked.insert(Instant::now())
            }
        };
        let late = asked.elapsed() >= self.limit;
        // Usually it takes less than a millisecond.
        let moment = Duration::from_millis(if late { 0 } else { 20 });
        match self.made.recv_timeout(moment) {
            Ok(made) => {
                self.asked = None;
                made.map(Some)
            }
            Err(mpsc::RecvTimeoutError::Timeout) if !late => Ok(None),
            Err(_) => bail!("the graphics driver gives no memory for pictures"),
        }
    }
}

/// A graphics card the X server draws on, and how it copies a window or its screen there.
pub(super) struct Card {
    memory: Supply,
    depth: u8,
    copy: u32,
}
impl Card {
    /// Fails where the X server doesn't draw on the card at `node`.
    pub fn open(c: &RustConnection, target: &Target, node: &Path) -> Result<Self> {
        ensure!(
            c.extension_information(dri3::X11_EXTENSION_NAME)?.is_some(),
            "the X server doesn't draw on a graphics card"
        );
        let version = c.dri3_query_version(1, 2)?.reply()?;
        ensure!(
            (version.major_version, version.minor_version) >= (1, 2),
            "the X server can't share pictures on a graphics card"
        );
        let depth = c.get_geometry(target.drawable)?.reply()?.depth;
        let known = c
            .dri3_get_supported_modifiers(target.window, depth, 32)?
            .reply()?;
        let mut layouts = if known.window_modifiers.is_empty() {
            known.screen_modifiers
        } else {
            known.window_modifiers
        };
        layouts.retain(|layout| readable(*layout));
        let copy = c.generate_id()?;
        // The screen's picture includes its windows.
        let how = CreateGCAux::new()
            .subwindow_mode(SubwindowMode::INCLUDE_INFERIORS)
            .graphics_exposures(0);
        c.create_gc(copy, target.drawable, &how)?.check()?;
        let (width, height) = size(target)?;
        let (node, fourcc) = (node.to_owned(), target.fourcc);
        let mut gbm = None;
        let memory = Supply::new(move || {
            let gbm = match &gbm {
                Some(gbm) => gbm,
                None => gbm.insert(Gbm::open(Some(&node))?),
            };
            Ok(gbm.allocate(width, height, fourcc, &layouts)?.export())
        })?;
        Ok(Self {
            memory,
            depth,
            copy,
        })
    }
}

enum Memory {
    Shared {
        segment: u32,
        data: NonNull<u8>,
        len: usize,
    },
    /// The X server's name for the memory goes with the connection.
    Card {
        pixmap: u32,
        copy: u32,
        memory: Exported,
    },
}

pub(super) struct Buffer {
    memory: Memory,
    width: u32,
    height: u32,
    fourcc: u32,
}

// SAFETY: the memory is independent of the creating thread and lives until the final Arc drops.
unsafe impl Send for Buffer {}
// SAFETY: only snapshot(), with unique access, requests a server write and waits for its
// completion before sharing the picture with readers.
unsafe impl Sync for Buffer {}

fn size(target: &Target) -> Result<(u32, u32)> {
    let width = u32::from(target.rect.width);
    let height = u32::from(target.rect.height);
    ensure!(
        (1..=16_384).contains(&width) && (1..=16_384).contains(&height),
        "invalid X11 frame size"
    );
    Ok((width, height))
}

impl Buffer {
    /// None while the graphics card's memory isn't there yet.
    pub(super) fn new(
        c: &RustConnection,
        target: &Target,
        card: Option<&mut Card>,
    ) -> Result<Option<Self>> {
        let (width, height) = size(target)?;
        let memory = match card {
            Some(card) => match card.memory.next()? {
                Some(memory) => Self::on_card(c, target, card, memory)?,
                None => return Ok(None),
            },
            None => Self::shared(c, width * height * 4)?,
        };
        Ok(Some(Self {
            memory,
            width,
            height,
            fourcc: target.fourcc,
        }))
    }

    /// The X server no longer needs this one's memory.
    pub(super) fn forget(&self, c: &RustConnection) {
        if let Memory::Card { pixmap, .. } = self.memory {
            // As an event its error would end the capture that goes on without the card.
            if let Ok(freed) = c.free_pixmap(pixmap) {
                freed.ignore_error();
            }
        }
    }

    fn on_card(
        c: &RustConnection,
        target: &Target,
        card: &Card,
        memory: Exported,
    ) -> Result<Memory> {
        let (width, height) = size(target)?;
        let pixmap = c.generate_id()?;
        let plane = |index: usize| {
            memory
                .planes
                .get(index)
                .map_or((0, 0), |plane| (plane.stride, plane.offset))
        };
        let fds = memory
            .fds
            .iter()
            .map(|fd| Ok(fd.try_clone()?))
            .collect::<Result<Vec<_>>>()?;
        let [first, second, third, fourth] = [0, 1, 2, 3].map(plane);
        c.dri3_pixmap_from_buffers(
            pixmap,
            target.window,
            width as u16,
            height as u16,
            first.0,
            first.1,
            second.0,
            second.1,
            third.0,
            third.1,
            fourth.0,
            fourth.1,
            card.depth,
            32,
            memory.modifier,
            fds,
        )?
        .check()
        .context("the X server refused memory of the graphics card")?;
        Ok(Memory::Card {
            pixmap,
            copy: card.copy,
            memory,
        })
    }

    fn shared(c: &RustConnection, size: u32) -> Result<Memory> {
        let segment = c.generate_id()?;
        let fd = File::from(c.shm_create_segment(segment, size, false)?.reply()?.shm_fd);
        ensure!(
            fd.metadata()?.len() >= u64::from(size),
            "short XShm segment"
        );
        let len = size as usize;
        // SAFETY: a new nonempty shared mapping within the verified file length.
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd.as_raw_fd(),
                0,
            )
        };
        ensure!(ptr != libc::MAP_FAILED, std::io::Error::last_os_error());
        let data = NonNull::new(ptr.cast()).context("null XShm mapping")?;
        Ok(Memory::Shared { segment, data, len })
    }

    pub(super) fn snapshot(
        slot: &mut Arc<Self>,
        c: &RustConnection,
        target: &Target,
        mut cursor: Option<&mut Cursor>,
    ) -> Result<Frame> {
        let b = Arc::get_mut(slot).context("X11 frame still in use")?;
        let r = target.rect;
        match &b.memory {
            Memory::Shared { segment, data, len } => {
                let copy = c.shm_get_image(
                    target.drawable,
                    r.x,
                    r.y,
                    r.width,
                    r.height,
                    u32::MAX,
                    ImageFormat::Z_PIXMAP.into(),
                    *segment,
                    0,
                )?;
                if let Some(cursor) = cursor.as_deref_mut() {
                    cursor.update(c, target)?;
                }
                ensure!(copy.reply()?.size as usize == *len, "incomplete XShm image");
                if let Some(cursor) = cursor {
                    // SAFETY: the server's write completed and get_mut guarantees there are no
                    // readers.
                    let bytes = unsafe { std::slice::from_raw_parts_mut(data.as_ptr(), *len) };
                    cursor.paint(bytes, b.width, b.fourcc);
                }
            }
            Memory::Card { pixmap, copy, .. } => {
                ensure!(cursor.is_none(), "no pointer is drawn on the graphics card");
                let copied = c.copy_area(
                    target.drawable,
                    *pixmap,
                    *copy,
                    r.x,
                    r.y,
                    0,
                    0,
                    r.width,
                    r.height,
                )?;
                // One pixel of the copy: the server has it only when the card has finished, with
                // every driver.
                let pixel = c
                    .get_image(ImageFormat::Z_PIXMAP, *pixmap, 0, 0, 1, 1, u32::MAX)?
                    .reply();
                copied.check()?;
                pixel?;
            }
        }
        Ok(Frame {
            buffer: slot.clone(),
            stamp: rubylight_linux_wlcapture::monotonic_ns(),
        })
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        if let Memory::Shared { data, len, .. } = self.memory {
            // SAFETY: this is the last reference to the original mapping.
            unsafe { libc::munmap(data.as_ptr().cast(), len) };
        }
    }
}

pub(in super::super) struct Frame {
    buffer: Arc<Buffer>,
    stamp: u64,
}

impl Frame {
    pub fn width(&self) -> u32 {
        self.buffer.width
    }
    pub fn height(&self) -> u32 {
        self.buffer.height
    }
    pub fn stride(&self) -> u32 {
        match &self.buffer.memory {
            Memory::Shared { .. } => self.buffer.width * 4,
            Memory::Card { memory, .. } => memory.planes.first().map_or(0, |plane| plane.stride),
        }
    }
    pub fn modifier(&self) -> u64 {
        match &self.buffer.memory {
            Memory::Shared { .. } => 0,
            Memory::Card { memory, .. } => memory.modifier,
        }
    }
    pub fn fourcc(&self) -> u32 {
        self.buffer.fourcc
    }
    pub fn presented_ns(&self) -> u64 {
        self.stamp
    }
    pub fn bytes(&self) -> Option<&[u8]> {
        match &self.buffer.memory {
            Memory::Shared { data, len, .. } => {
                // SAFETY: the Arc keeps the completed frame mapped and excludes a later capture.
                Some(unsafe { std::slice::from_raw_parts(data.as_ptr(), *len) })
            }
            Memory::Card { .. } => None,
        }
    }
    pub fn dmabuf(&self) -> Option<impl Iterator<Item = (&OwnedFd, &PlaneLayout)>> {
        match &self.buffer.memory {
            Memory::Shared { .. } => None,
            Memory::Card { memory, .. } => Some(memory.fds.iter().zip(&memory.planes)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_driver_that_gives_no_memory_holds_nobody_up_and_is_given_up() {
        let mut quick = Supply::new(|| Ok(7)).unwrap();
        for _ in 0..3 {
            let until = Instant::now() + Duration::from_secs(20);
            let made = loop {
                if let Some(made) = quick.next().unwrap() {
                    break made;
                }
                assert!(Instant::now() < until);
            };
            assert_eq!(made, 7);
        }
        let (never, wait) = mpsc::channel::<()>();
        let mut hangs = Supply::new(move || Ok(wait.recv()?)).unwrap();
        assert!(hangs.next().unwrap().is_none());
        hangs.limit = Duration::ZERO;
        assert!(hangs.next().is_err() && hangs.next().is_err());
        drop(never);
    }
}
