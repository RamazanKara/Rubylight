//! Captured pictures: in the memory of the display driver or the compositor, or in ours.
use super::{Device, route::Maker, source::Frame};
use crate::cursor::Cursor;
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use rubylight_linux_convert as convert;
use rubylight_linux_encode as encode;
use rubylight_linux_vdisplay as vdisplay;
use std::{os::fd::AsRawFd, sync::Arc, time::Instant};

pub use butterpollo_media_policy::capture_policy::picture::{Image, Pixel, PointerShape};

enum Memory {
    Compositor(Frame),
    Driver {
        frame: vdisplay::Frame,
        /// Rows and columns before the shown part.
        offset: (u32, u32),
    },
    Own {
        bytes: Vec<u8>,
        stride: usize,
        fourcc: u32,
    },
}
/// The memory of one picture. It goes back to where it came from when the last user drops it.
pub struct Picture {
    memory: Memory,
    width: u32,
    height: u32,
}
impl Picture {
    /// One immutable black frame. The stream repeats it while no app window can be shown.
    pub(super) fn blank() -> Self {
        Self::own(320, 180, 320 * 4, convert::XRGB8888, vec![0; 320 * 180 * 4])
    }
    pub(super) fn compositor(frame: Frame) -> Self {
        if let Frame::Copy(copy) = &frame
            && (copy.transform != 0 || copy.upside_down)
            && let Some(bytes) = copy.bytes()
        {
            let size = (copy.width() as usize, copy.height() as usize);
            let (width, bytes) = upright(
                bytes,
                copy.stride() as usize,
                size,
                copy.transform,
                copy.upside_down,
            );
            let height = bytes.len() / (width * 4);
            return Self::own(width as u32, height as u32, width * 4, copy.fourcc(), bytes);
        }
        Self {
            width: frame.width(),
            height: frame.height(),
            memory: Memory::Compositor(frame),
        }
    }
    pub(super) fn driver(frame: vdisplay::Frame) -> Self {
        let info = frame.info();
        // Whole pixels of 16.16 numbers.
        let [x, y, width, height] = info.source.map(|side| side >> 16);
        let inside = width > 0
            && height > 0
            && x.checked_add(width).is_some_and(|end| end <= info.width)
            && y.checked_add(height).is_some_and(|end| end <= info.height);
        let ((x, y), (width, height)) = if inside {
            ((x, y), (width, height))
        } else {
            ((0, 0), (info.width, info.height))
        };
        Self {
            memory: Memory::Driver {
                frame,
                offset: (x, y),
            },
            width,
            height,
        }
    }
    fn own(width: u32, height: u32, stride: usize, fourcc: u32, bytes: Vec<u8>) -> Self {
        Self {
            memory: Memory::Own {
                bytes,
                stride,
                fourcc,
            },
            width,
            height,
        }
    }
    pub fn fourcc(&self) -> u32 {
        match &self.memory {
            Memory::Compositor(frame) => frame.fourcc(),
            Memory::Driver { frame, .. } => frame.info().fourcc,
            Memory::Own { fourcc, .. } => *fourcc,
        }
    }
    /// Calls `read` with the picture's bytes and stride; `None` when only a GPU can read it.
    pub fn with_bytes<R>(&self, read: impl FnOnce(&[u8], usize) -> R) -> Result<Option<R>> {
        Ok(match &self.memory {
            Memory::Compositor(frame) => frame
                .bytes()
                .map(|bytes| read(bytes, frame.stride() as usize)),
            Memory::Driver { frame, offset } => {
                let image = frame
                    .map()
                    .context("the display's picture cannot be read")?;
                let start = offset.1 as usize * image.stride() + offset.0 as usize * 4;
                Some(read(&image.bytes()[start..], image.stride()))
            }
            Memory::Own { bytes, stride, .. } => Some(read(bytes, *stride)),
        })
    }
    /// Whose buffer it is, to tell whether a GPU imports such ones. `None`: memory.
    pub(crate) fn maker(&self) -> Option<Maker> {
        self.on_gpu().then_some(match self.memory {
            Memory::Driver { .. } => Maker::Display,
            _ => Maker::Capture,
        })
    }
    /// Whether an encoder on the GPU can take the picture's buffer: not when only a part of it
    /// is shown, since encoders read buffers from their first pixel.
    pub(crate) fn on_gpu(&self) -> bool {
        match &self.memory {
            Memory::Compositor(frame) => frame.on_gpu(),
            Memory::Driver { offset, .. } => *offset == (0, 0),
            Memory::Own { .. } => false,
        }
    }
    /// Whether the CPU can read the picture.
    pub(crate) fn readable(&self) -> bool {
        match &self.memory {
            Memory::Compositor(frame) => frame.bytes().is_some(),
            // Linear, or a driver that does not say.
            Memory::Driver { frame, .. } => frame.info().modifier.is_none_or(|kind| kind == 0),
            Memory::Own { .. } => true,
        }
    }
    /// Waits, at most a second, until the compositor has finished drawing the picture.
    pub(crate) fn drawn(&self) -> Result<()> {
        let plane = match &self.memory {
            Memory::Driver { frame, .. } => return Ok(frame.drawn()?),
            Memory::Compositor(frame) => frame.dmabuf().and_then(|planes| planes.first().copied()),
            Memory::Own { .. } => None,
        };
        if let Some((fd, ..)) = plane {
            // SAFETY: the picture keeps the descriptor open for longer than this borrow.
            let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
            let mut wait = [rustix::event::PollFd::new(
                &fd,
                rustix::event::PollFlags::IN,
            )];
            let limit = rustix::time::Timespec {
                tv_sec: 1,
                tv_nsec: 0,
            };
            ensure!(
                rustix::io::retry_on_intr(|| rustix::event::poll(&mut wait, Some(&limit)))? > 0,
                "the compositor did not finish drawing a picture"
            );
        }
        Ok(())
    }
    /// The picture as a GPU buffer. The descriptors live as long as it does.
    pub(crate) fn dmabuf(&self) -> Result<Option<encode::DmaBuf>> {
        let plane = |fd: i32, offset: u32, stride: u32| encode::DmaBufPlane { fd, offset, stride };
        Ok(match &self.memory {
            Memory::Compositor(frame) => frame.dmabuf().map(|planes| encode::DmaBuf {
                planes: planes
                    .into_iter()
                    .map(|(fd, offset, stride)| plane(fd, offset, stride))
                    .collect(),
                fourcc: frame.fourcc(),
                width: frame.width(),
                height: frame.height(),
                modifier: frame.modifier(),
            }),
            Memory::Driver { frame, .. } => {
                if !self.on_gpu() {
                    return Ok(None);
                }
                let info = frame.info();
                frame.drawn()?;
                let fds = frame.dmabuf()?;
                Some(encode::DmaBuf {
                    planes: info
                        .planes
                        .iter()
                        .enumerate()
                        .filter_map(|(index, layout)| {
                            let fd = fds.get(index).or_else(|| fds.first())?;
                            Some(plane(fd.as_raw_fd(), layout.offset, layout.stride))
                        })
                        .collect(),
                    fourcc: info.fourcc,
                    width: self.width,
                    height: self.height,
                    modifier: info.modifier.unwrap_or(0),
                })
            }
            Memory::Own { .. } => None,
        })
    }
}

/// A turned monitor's picture as its user sees it: the width and the pixels without gaps.
/// `transform` is `wl_output.transform`, `upside_down` tells that the last row comes first.
fn upright(
    from: &[u8],
    stride: usize,
    (columns, rows): (usize, usize),
    transform: u32,
    upside_down: bool,
) -> (usize, Vec<u8>) {
    /// Pixels on a side of the squares copied at once, so that both pictures stay in the cache.
    const SQUARE: usize = 32;
    let transform = transform & 7;
    let (width, height) = if transform & 1 == 1 {
        (rows, columns)
    } else {
        (columns, rows)
    };
    let place = |x: usize, y: usize| {
        let (left, up) = (width - 1 - x, height - 1 - y);
        let (column, row) = match transform {
            1 => (y, left),
            2 => (left, up),
            3 => (up, x),
            4 => (left, y),
            5 => (y, x),
            6 => (x, up),
            7 => (up, left),
            _ => (x, y),
        };
        let row = if upside_down { rows - 1 - row } else { row };
        row * stride + column * 4
    };
    let step = if width > 1 {
        place(1, 0).wrapping_sub(place(0, 0))
    } else {
        0
    };
    let mut to = vec![0; width * height * 4];
    to.par_chunks_mut(width * 4 * SQUARE)
        .enumerate()
        .for_each(|(band, lines)| {
            for x in (0..width).step_by(SQUARE) {
                let end = (x + SQUARE).min(width);
                for (line, to) in lines.chunks_mut(width * 4).enumerate() {
                    let mut at = place(x, band * SQUARE + line);
                    for pixel in to[x * 4..end * 4].as_chunks_mut::<4>().0 {
                        pixel.copy_from_slice(&from[at..at + 4]);
                        at = at.wrapping_add(step);
                    }
                }
            }
        });
    (width, to)
}

/// One captured picture, shared with every stream that shows it.
#[derive(Clone)]
pub struct GpuImage {
    pub(crate) cursor: Option<Cursor>,
    /// Whether the pointer is left out of the picture and given beside it.
    pub(crate) separated_cursor: bool,
    pub width: u32,
    pub height: u32,
    pub pixel: Pixel,
    /// When the display showed it.
    pub captured: Instant,
    /// When this process learned of it.
    pub detected: Instant,
    /// The source's own stamp, for diagnostics.
    pub wgc_stamp: Option<Instant>,
    pub acquired: Instant,
    /// Only needed when drawing completes asynchronously after publication.
    pub drawn: Option<butterpollo_media_policy::drawing_wait::Drawn>,
    /// Always `None`: only Windows has a display driver that copies the pictures.
    pub copied_from: Option<u64>,
    /// When the capture gave it to the stream.
    pub published: Instant,
    pub gpu: Device,
    pub texture: Arc<Picture>,
    pub focus: Option<bool>,
    /// The publication that first showed this content; 0 when unset.
    pub origin: u64,
    /// False when only the pointer changed.
    pub desktop_updated: bool,
}
impl GpuImage {
    pub(super) fn new(gpu: Device, picture: Picture, pixel: Pixel) -> Self {
        let now = Instant::now();
        Self {
            cursor: None,
            separated_cursor: false,
            width: picture.width,
            height: picture.height,
            pixel,
            captured: now,
            detected: now,
            wgc_stamp: None,
            acquired: now,
            drawn: None,
            copied_from: None,
            published: now,
            gpu,
            texture: Arc::new(picture),
            focus: None,
            origin: 0,
            desktop_updated: true,
        }
    }
    pub fn cursor_separated(&self) -> bool {
        self.separated_cursor
    }
    pub fn pointer(&self) -> Option<PointerShape<'_>> {
        self.cursor.as_ref().map(Cursor::shape)
    }
    /// Takes `source`'s times, pointer and identity, for a picture made from it.
    pub fn inherit(&mut self, source: &GpuImage) {
        let (gpu, texture) = (self.gpu.clone(), self.texture.clone());
        let (width, height, pixel) = (self.width, self.height, self.pixel);
        *self = Self {
            gpu,
            texture,
            width,
            height,
            pixel,
            ..source.clone()
        };
    }
    pub fn in_hdr(&self) -> Option<bool> {
        if matches!(self.pixel, Pixel::RgbaF16Pq | Pixel::Rgba10Pq) {
            Some(true)
        } else {
            self.gpu.display_in_hdr()
        }
    }
    pub fn read_as_hdr10(&self) -> Option<Self> {
        (self.pixel == Pixel::RgbaF16).then(|| Self {
            pixel: Pixel::RgbaF16Pq,
            ..self.clone()
        })
    }

    pub fn clear_cursor_sdr_white(&mut self) {
        if let Some(cursor) = &mut self.cursor {
            cursor.sdr_white_nits = None;
        }
    }
    /// For a device that draws the pointer itself.
    pub fn leave_pointer_out(&mut self) {
        self.cursor = None;
    }
    pub fn clone_for_encode(&self, captured: Option<Instant>, keep_pointer: bool) -> Self {
        let mut clone = self.clone();
        clone.captured = captured.unwrap_or(self.captured);
        if !keep_pointer {
            clone.cursor = None;
        }
        clone
    }
    /// A copy on the CPU with the pointer drawn in.
    pub fn readback(&self) -> Result<Image> {
        let fourcc = self.texture.fourcc();
        let (width, height) = (self.width as usize, self.height as usize);
        let stride = width * 4;
        let mut bytes = self
            .texture
            .with_bytes(|from, from_stride| {
                let mut bytes = Vec::with_capacity(stride * height);
                for row in from.chunks(from_stride).take(height) {
                    bytes.extend_from_slice(&row[..stride]);
                }
                bytes
            })?
            .context(
                "the picture is in GPU memory; capture with the software encoder to read it",
            )?;
        let ten_bit = self.pixel == Pixel::Rgba10Pq;
        if let Some(cursor) = &self.cursor {
            cursor.draw(
                &mut bytes,
                stride,
                (self.width, self.height),
                [0, 0],
                fourcc,
                ten_bit.then(|| self.gpu.sdr_white_nits()),
            );
        }
        for pixel in bytes.as_chunks_mut::<4>().0 {
            let value = u32::from_le_bytes([pixel[0], pixel[1], pixel[2], pixel[3]]);
            pixel.copy_from_slice(&repack(value, fourcc, ten_bit).to_le_bytes());
        }
        Ok(Image {
            width: self.width,
            height: self.height,
            stride,
            bytes,
            captured: self.captured,
            pixel: self.pixel,
        })
    }
    /// The picture `image` as a captured one.
    pub fn upload(gpu: &Device, image: &Image) -> Result<Self> {
        let (width, height) = (image.width as usize, image.height as usize);
        let fourcc = match image.pixel {
            Pixel::Bgra8 => convert::XRGB8888,
            Pixel::Rgba10Pq => convert::XBGR2101010,
            Pixel::RgbaF16 | Pixel::RgbaF16Pq => {
                anyhow::bail!("this capture does not support half-float pictures")
            }
        };
        let needed = image.stride.checked_mul(height);
        ensure!(
            width > 0
                && height > 0
                && width.checked_mul(4).is_some_and(|row| image.stride >= row)
                && needed.is_some_and(|needed| image.bytes.len() >= needed),
            "invalid picture"
        );
        let picture = Picture::own(
            image.width,
            image.height,
            image.stride,
            fourcc,
            image.bytes.clone(),
        );
        let mut uploaded = Self::new(gpu.clone(), picture, image.pixel);
        uploaded.captured = image.captured;
        uploaded.detected = image.captured;
        Ok(uploaded)
    }
}

/// One authorized MCP snapshot. Only protocols that accept this exact connector
/// are safe here. A portal chooser could pick another display or change permissions.
pub fn capture_output_rgba(output: &str) -> Result<(u32, u32, Vec<u8>)> {
    use rubylight_linux_desktop::gamescope;
    use rubylight_linux_screencast as cast;
    use rubylight_linux_wlcapture as wl;

    ensure!(
        !output.is_empty() && output != gamescope::OUTPUT && !gamescope::reserved(),
        "a desktop output is required"
    );
    let display = super::displays()?
        .into_iter()
        .find(|d| d.display_name == output)
        .context("the requested output is unavailable")?;
    let options = wl::Options {
        output: Some(output.into()),
        cursor: true,
        ..Default::default()
    };
    let mut source = match wl::Capture::open(&options) {
        Ok(copy) => super::source::Source::Copy(copy),
        Err(wl::Error::Unsupported | wl::Error::Connect(_)) => {
            let options = cast::Options {
                output: options.output,
                connection: rubylight_linux_desktop::connect().ok(),
                cursor: true,
                refresh_mhz: display.refresh_mhz,
                ..Default::default()
            };
            let game_mode = rubylight_linux_desktop::game_mode::active();
            let first = if game_mode {
                cast::Way::GameMode
            } else {
                cast::Way::Mutter
            };
            let capture = match cast::Capture::open_way(first, &options) {
                Err(cast::Error::Unsupported) => {
                    cast::Capture::open_way(cast::Way::Kwin, &options)?
                }
                result => result?,
            };
            super::source::Source::Cast {
                capture,
                game: None,
                share: None,
                size: None,
                still: game_mode
                    .then(rubylight_linux_desktop::game_mode::Still::watch)
                    .transpose()?,
                curtain: None,
            }
        }
        Err(error) => return Err(error.into()),
    };
    let frame = source
        .next(Some(Instant::now() + super::WGC_START_TIMEOUT))?
        .context("the desktop gave no picture")?;
    let picture = Picture::compositor(frame);
    let (width, height) = (picture.width, picture.height);
    ensure!(
        !gamescope::reserved() && (width, height) == (display.width, display.height),
        "the selected output changed during capture"
    );
    let fourcc = picture.fourcc();
    let rgba = picture
        .with_bytes(|bytes, stride| rgba(bytes, stride, (width, height), fourcc))?
        .context("the desktop gave no readable pixels")??;
    Ok((width, height, rgba))
}
fn rgba(bytes: &[u8], stride: usize, (width, height): (u32, u32), fourcc: u32) -> Result<Vec<u8>> {
    let row = width as usize * 4;
    ensure!(
        row > 0
            && height > 0
            && stride >= row
            && bytes.len() >= (height as usize - 1) * stride + row,
        "the capture is incomplete"
    );
    let mut rgba = Vec::with_capacity(row * height as usize);
    for line in bytes.chunks(stride).take(height as usize) {
        for pixel in line[..row].as_chunks::<4>().0 {
            let [b, g, r, a] = repack(u32::from_le_bytes(*pixel), fourcc, false).to_le_bytes();
            rgba.extend([r, g, b, a]);
        }
    }
    Ok(rgba)
}

/// A pixel of the layout `fourcc` as opaque BGRA, or as RGBA with 10 bits a colour.
fn repack(value: u32, fourcc: u32, ten_bit: bool) -> u32 {
    let ten = matches!(
        fourcc,
        convert::XRGB2101010 | convert::ARGB2101010 | convert::XBGR2101010 | convert::ABGR2101010
    );
    let red_first = matches!(
        fourcc,
        convert::XBGR8888 | convert::ABGR8888 | convert::XBGR2101010 | convert::ABGR2101010
    );
    let (bits, mask) = if ten { (10, 0x3ff) } else { (8, 0xff) };
    let (low, middle, high) = (
        value & mask,
        value >> bits & mask,
        value >> (2 * bits) & mask,
    );
    let (red, blue) = if red_first { (low, high) } else { (high, low) };
    let depth = |value: u32| match (ten, ten_bit) {
        (true, false) => value >> 2,
        (false, true) => value << 2 | value >> 6,
        _ => value,
    };
    let (red, green, blue) = (depth(red), depth(middle), depth(blue));
    if ten_bit {
        3 << 30 | blue << 20 | green << 10 | red
    } else {
        0xff << 24 | red << 16 | green << 8 | blue
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How a compositor lays `wanted`, `width` pixels wide, into a turned monitor's buffer: the
    /// monitor's own top row is the picture's right edge at 90, its left edge at 270.
    #[test]
    fn turned_pictures_come_out_upright() {
        let pixels = |numbers: &[u8]| numbers.iter().flat_map(|n| [*n; 4]).collect::<Vec<u8>>();
        // 1 2 3
        // 4 5 6
        let wanted = pixels(&[1, 2, 3, 4, 5, 6]);
        for (transform, size, buffer) in [
            (0, (3, 2), [1, 2, 3, 4, 5, 6]),
            (1, (2, 3), [3, 6, 2, 5, 1, 4]),
            (2, (3, 2), [6, 5, 4, 3, 2, 1]),
            (3, (2, 3), [4, 1, 5, 2, 6, 3]),
            (4, (3, 2), [3, 2, 1, 6, 5, 4]),
            (5, (2, 3), [1, 4, 2, 5, 3, 6]),
            (6, (3, 2), [4, 5, 6, 1, 2, 3]),
            (7, (2, 3), [6, 3, 5, 2, 4, 1]),
        ] {
            let stride = size.0 * 4 + 8;
            let mut rows: Vec<Vec<u8>> = pixels(&buffer)
                .chunks(size.0 * 4)
                .map(|row| [row, &[0xee; 8]].concat())
                .collect();
            let turned = upright(&rows.concat(), stride, size, transform, false);
            assert_eq!(turned, (3, wanted.clone()), "{transform}");
            rows.reverse();
            let turned = upright(&rows.concat(), stride, size, transform, true);
            assert_eq!(turned, (3, wanted.clone()), "{transform} upside down");
        }
    }

    #[test]
    fn layouts_become_bgra() {
        assert_eq!(repack(0x0012_3456, convert::XRGB8888, false), 0xff12_3456);
        assert_eq!(repack(0x0056_3412, convert::XBGR8888, false), 0xff12_3456);
        let ten = 0x3ff << 20 | 0x200 << 10;
        assert_eq!(repack(ten, convert::XRGB2101010, false), 0xffff_8000);
        assert_eq!(
            repack(ten, convert::XRGB2101010, true),
            3 << 30 | 0x200 << 10 | 0x3ff
        );
    }
}
