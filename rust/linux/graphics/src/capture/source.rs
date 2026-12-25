//! The compositor's pictures, whichever way the desktop gives them: the capture protocols of
//! wlroots and its kin, else the desktop's screen cast.
use super::{WindowTarget, window, x11};
use anyhow::{Result, anyhow};
use rubylight_linux_desktop::{self as desktop, gamescope, windows};
use rubylight_linux_screencast as cast;
use rubylight_linux_wlcapture::{self as wl, Error, Options, Share};
use std::{
    os::fd::{AsRawFd, BorrowedFd},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::Instant,
};

static PORTAL_DIRECTORY: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Only a host with an explicit profile keeps permission to share a screen.
pub fn set_portal_directory(profile: &Path) {
    *PORTAL_DIRECTORY
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = std::path::absolute(profile).ok();
}

// One for each stream, so its size does not matter.
#[allow(clippy::large_enum_variant)]
pub(super) enum Source {
    Copy(wl::Capture),
    X11(x11::Capture),
    Cast {
        capture: cast::Capture,
        game: Option<gamescope::Session>,
        share: Option<Share>,
        /// Of the first picture. The stream follows a mode change by itself; the host does not.
        size: Option<(u32, u32)>,
        still: Option<desktop::game_mode::Still>,
        curtain: Option<gamescope::Curtain>,
    },
}
pub(super) enum Frame {
    Copy(wl::Frame),
    X11(x11::Frame),
    Cast(cast::Frame),
}
/// One plane of a GPU buffer: descriptor, offset and stride.
pub(super) type Plane = (i32, u32, u32);

impl Source {
    /// Opens the capture with GPU buffers when they are wanted. Where the compositor shares
    /// none, pictures come through shared memory and the encoder uploads them.
    pub fn open(options: &mut Options, refresh_mhz: u32) -> Result<Self> {
        if options.output.as_deref() == Some(gamescope::OUTPUT) {
            let game =
                gamescope::current()?.ok_or_else(|| anyhow!("The game's display has closed"))?;
            // Gamescope shares only linear buffers. Ask for its exact output size and keep
            // the stream on this node even if the encoder has to upload from shared memory.
            let way = cast::Way::Gamescope {
                node: game.video.node,
                cookie: game.video.cookie,
                serial: game.video.serial,
                width: game.width,
                height: game.height,
            };
            let wanted = cast::Options {
                refresh_mhz,
                hdr: options.ten_bit,
                modifiers: if options.dmabuf.is_some() {
                    vec![0]
                } else {
                    Vec::new()
                },
                ..Default::default()
            };
            let capture = cast::Capture::open_way(way, &wanted)?;
            anyhow::ensure!(game.alive(), "Gamescope stopped during capture setup");
            return Ok(Self::Cast {
                capture,
                share: options.dmabuf.as_ref().map(|_| Share::Linear),
                size: Some((game.width, game.height)),
                curtain: (game.stage.clone().map(gamescope::Curtain::new)).transpose()?,
                game: Some(game),
                still: None,
            });
        }
        anyhow::ensure!(!gamescope::reserved(), "A private game is using capture");
        let name = options.output.as_deref().unwrap_or("");
        let target = WindowTarget::parse(name)?;
        if desktop::game_mode::active() {
            anyhow::ensure!(
                target.is_none(),
                "Game Mode shows one app at a time. Stream Desktop instead of a window."
            );
            let wanted = cast::Options {
                connection: Some(desktop::connect()?),
                refresh_mhz,
                // As above: linear buffers only.
                modifiers: options.dmabuf.iter().map(|_| 0).collect(),
                ..Default::default()
            };
            let capture = cast::Capture::open_way(cast::Way::GameMode, &wanted)?;
            return Ok(Self::Cast {
                capture,
                share: options.dmabuf.as_ref().map(|_| Share::Linear),
                size: None,
                game: None,
                still: Some(desktop::game_mode::Still::watch()?),
                curtain: None,
            });
        }
        if !desktop::is_wayland() && std::env::var_os("DISPLAY").is_some() {
            options.dmabuf = None;
            let app = target.as_ref().map(window::resolve).transpose()?;
            return x11::Capture::open(
                target.as_ref().map_or(name, |t| &t.display),
                app.map(|w| (w.id, w.pid)),
                options.cursor,
                refresh_mhz,
            )
            .map(Self::X11);
        }
        let id = if let Some(target) = target {
            match window::resolve(&target)?.source {
                Some(windows::Source::Kwin(uuid)) => {
                    return Self::cast(options, refresh_mhz, |wanted| {
                        cast::Capture::open_kwin_window(wanted, &uuid)
                    });
                }
                Some(windows::Source::Mutter(token)) => {
                    return Self::cast(options, refresh_mhz, |wanted| {
                        cast::Capture::open_mutter_window(wanted, token)
                    });
                }
                Some(windows::Source::Foreign(id)) => Some(id),
                None => return Err(anyhow!("the desktop offers no capture of this window")),
            }
        } else {
            None
        };
        let open = |options: &Options| match id.as_deref() {
            Some(id) => wl::Capture::open_window(options, id),
            None => wl::Capture::open(options),
        };
        let copy = match open(options) {
            Err(Error::Buffer(why)) if options.dmabuf.is_some() => {
                tracing::warn!(%why, "the compositor shares no GPU buffers with the encoder's GPU; pictures are copied through memory, which costs latency");
                options.dmabuf = None;
                open(options)
            }
            opened => opened,
        };
        match copy {
            Ok(capture) => Ok(Self::Copy(capture)),
            Err(Error::Unsupported | Error::Connect(_)) if id.is_none() => {
                Self::cast(options, refresh_mhz, cast::Capture::open)
            }
            Err(error) => Err(anyhow!(error)),
        }
    }
    fn cast(
        options: &mut Options,
        refresh_mhz: u32,
        open: impl Fn(&cast::Options) -> Result<cast::Capture, cast::Error>,
    ) -> Result<Self> {
        let connection = rubylight_linux_desktop::connect().ok();
        let shared = options.dmabuf.as_ref().and_then(|wanted| {
            let gpu = cast::gpu(connection.as_ref()?);
            wl::shared_layouts(gpu.device, wanted.node.as_deref(), &gpu.layouts)
        });
        if shared.is_none() {
            options.dmabuf = None;
        }
        let (modifiers, share) = shared.unzip();
        let mut wanted = cast::Options {
            connection,
            output: options.output.clone(),
            cursor: options.cursor,
            cursor_metadata: true,
            refresh_mhz,
            modifiers: modifiers.unwrap_or_default(),
            render_node: options.dmabuf.as_ref().and_then(|gpu| gpu.node.clone()),
            hdr: options.ten_bit,
            permission: PORTAL_DIRECTORY
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        };
        let opened = match open(&wanted) {
            Err(error)
                if !wanted.modifiers.is_empty() && !matches!(error, cast::Error::Selection(_)) =>
            {
                tracing::warn!(%error, "the desktop's screen cast shares no GPU buffers; pictures are copied through memory, which costs latency");
                options.dmabuf = None;
                wanted.modifiers.clear();
                open(&wanted)
            }
            opened => opened,
        };
        match opened {
            Ok(capture) => Ok(Self::Cast {
                capture,
                game: None,
                share: share.filter(|_| options.dmabuf.is_some()),
                size: None,
                still: None,
                curtain: None,
            }),
            Err(error @ cast::Error::Selection(_)) => Err(error.into()),
            Err(error) => Err(anyhow!(
                "this desktop's screen cast is not available: {error}"
            )),
        }
    }
    pub fn protocol(&self) -> &'static str {
        match self {
            Self::Copy(capture) => capture.protocol(),
            Self::X11(_) => "x11",
            Self::Cast { capture, .. } => capture.protocol(),
        }
    }
    pub fn share(&self) -> Option<Share> {
        match self {
            Self::Copy(capture) => capture.share(),
            Self::X11(_) => None,
            Self::Cast { share, .. } => *share,
        }
    }
    pub fn next(&mut self, deadline: Option<Instant>) -> Result<Option<Frame>, Error> {
        match self {
            Self::Copy(capture) => Ok(capture.next(deadline)?.map(Frame::Copy)),
            Self::X11(capture) => Ok(capture.next(deadline)?.map(Frame::X11)),
            Self::Cast {
                capture,
                size,
                game,
                still,
                curtain,
                ..
            } => match capture.next(deadline) {
                Ok(Some(frame)) => {
                    if let Some(still) = still {
                        still.drawn();
                    }
                    if let Some(curtain) = curtain {
                        curtain.drawn();
                    }
                    if game.as_ref().is_some_and(|game| !game.alive()) {
                        return Err(Error::OutputGone);
                    }
                    let now = (frame.width(), frame.height());
                    if *size.get_or_insert(now) != now {
                        return Err(Error::Changed);
                    }
                    Ok(Some(Frame::Cast(frame)))
                }
                Ok(None) => Ok(None),
                // A private game has one fixed producer. Do not retry on another connection
                // when it disappears. A later client resume must revalidate the original pin.
                Err(error) if game.is_some() => Err(Error::Lost(format!("Gamescope: {error}"))),
                // The output changed or went; opening the cast again tells which.
                Err(error) => {
                    tracing::info!(%error, "the screen cast ended");
                    Err(Error::Changed)
                }
            },
        }
    }
    pub fn poll_fd(&self) -> BorrowedFd<'_> {
        match self {
            Self::Copy(capture) => capture.poll_fd(),
            Self::X11(capture) => capture.poll_fd(),
            Self::Cast { capture, .. } => capture.poll_fd(),
        }
    }
}
macro_rules! frame_value {
    ($self:ident, $frame:ident => $value:expr) => {
        match $self {
            Frame::Copy($frame) => $value,
            Frame::Cast($frame) => $value,
            Frame::X11($frame) => $value,
        }
    };
    ($self:ident, $frame:ident => $value:expr, $x11:expr) => {
        match $self {
            Frame::Copy($frame) => $value,
            Frame::Cast($frame) => $value,
            Frame::X11(_) => $x11,
        }
    };
}
impl Frame {
    pub fn width(&self) -> u32 {
        frame_value!(self, frame => frame.width())
    }
    pub fn height(&self) -> u32 {
        frame_value!(self, frame => frame.height())
    }
    pub fn fourcc(&self) -> u32 {
        frame_value!(self, frame => frame.fourcc())
    }
    pub fn stride(&self) -> u32 {
        frame_value!(self, frame => frame.stride())
    }
    pub fn modifier(&self) -> u64 {
        frame_value!(self, frame => frame.modifier(), 0)
    }
    pub fn bytes(&self) -> Option<&[u8]> {
        frame_value!(self, frame => frame.bytes())
    }
    pub fn presented_ns(&self) -> u64 {
        match self {
            Self::Copy(frame) => frame.presented_ns,
            Self::Cast(frame) => frame.presented_ns(),
            Self::X11(frame) => frame.presented_ns(),
        }
    }
    pub fn on_gpu(&self) -> bool {
        frame_value!(self, frame => frame.dmabuf().is_some(), false)
    }
    pub fn dmabuf(&self) -> Option<Vec<Plane>> {
        frame_value!(self, frame => frame.dmabuf().map(|planes| {
            planes
                .map(|(fd, layout)| (fd.as_raw_fd(), layout.offset, layout.stride))
                .collect()
        }), None)
    }
}
