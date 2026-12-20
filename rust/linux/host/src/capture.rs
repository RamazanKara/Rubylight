//! Receives the frames gamescope shows, through PipeWire, and puts them in video memory.

use crate::{
    nvenc::{Mapped, Memory},
    video::Feed,
};
use anyhow::{Context, Result, anyhow, ensure};
use pipewire::{
    self as pw,
    properties::properties,
    spa::{
        buffer::{Data, DataType},
        param::{
            ParamType,
            format::{FormatProperties, MediaSubtype, MediaType},
            video::{VideoFormat, VideoInfoRaw},
        },
        pod::{Object, Pod, Property, PropertyFlags, Value, serialize::PodSerializer},
        utils::{Direction, Fraction, Id, Rectangle, SpaTypes},
    },
    stream::{Stream, StreamBox, StreamFlags, StreamState},
};
use std::{io::Cursor, os::fd::BorrowedFd, sync::Arc, thread::JoinHandle, time::Instant};

/// The frames to ask for. gamescope has them in its own size only, and stops giving any once
/// asked for another.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Format {
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// How many the app draws a second at most.
    pub(crate) fps: u32,
}

/// How gamescope hands its frames over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Handover {
    /// The memory it drew them in.
    Direct,
    /// Shared memory, which it first copies each frame to.
    Copied,
}

/// `DRM_FORMAT_MOD_LINEAR`: rows one after the other, the only layout gamescope offers.
const LINEAR: i64 = 0;

/// Turns a PipeWire object into the bytes its calls take.
pub(crate) fn serialize(object: Object) -> Result<Vec<u8>> {
    Ok(
        PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object))
            .map_err(|error| anyhow!("could not describe a PipeWire format: {error:?}"))?
            .0
            .into_inner(),
    )
}

impl Format {
    fn object(self, handover: Handover) -> Object {
        let id = |value| Value::Id(Id(value));
        // PipeWire takes a format with a modifier as a request for DMA-BUFs.
        let modifier = (handover == Handover::Direct).then(|| Property {
            key: FormatProperties::VideoModifier.as_raw(),
            flags: PropertyFlags::MANDATORY,
            value: Value::Long(LINEAR),
        });
        let properties = [
            (FormatProperties::MediaType, id(MediaType::Video.as_raw())),
            (
                FormatProperties::MediaSubtype,
                id(MediaSubtype::Raw.as_raw()),
            ),
            (
                FormatProperties::VideoFormat,
                id(VideoFormat::BGRx.as_raw()),
            ),
            (
                FormatProperties::VideoSize,
                Value::Rectangle(Rectangle {
                    width: self.width,
                    height: self.height,
                }),
            ),
            (
                FormatProperties::VideoFramerate,
                Value::Fraction(Fraction { num: 0, denom: 1 }),
            ),
        ];
        Object {
            type_: SpaTypes::ObjectParamFormat.as_raw(),
            id: ParamType::EnumFormat.as_raw(),
            properties: properties
                .into_iter()
                .map(|(key, value)| Property {
                    key: key.as_raw(),
                    flags: PropertyFlags::empty(),
                    value,
                })
                .chain(modifier)
                .collect(),
        }
    }
}

/// A running capture, which ends when this is dropped.
pub(crate) struct Capture {
    feed: Arc<Feed>,
    quit: pw::channel::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Capture {
    /// Captures PipeWire node `node` into a feed, which is closed if the capture fails.
    pub(crate) fn start(node: u32, format: Format) -> Result<Self> {
        let feed = Arc::new(Feed::new(format.width, format.height, format.fps)?);
        let (quit, quitting) = pw::channel::channel();
        let thread = std::thread::Builder::new()
            .name("capture".to_owned())
            .spawn({
                let feed = feed.clone();
                move || {
                    let reason = match run(node, format, &feed, quitting) {
                        Ok(()) => "the capture ended".to_owned(),
                        Err(error) => format!("{error:#}"),
                    };
                    feed.close(reason);
                }
            })?;
        Ok(Self {
            feed,
            quit,
            thread: Some(thread),
        })
    }

    pub(crate) fn feed(&self) -> Arc<Feed> {
        self.feed.clone()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // Fails only when the thread already ended.
        let _ = self.quit.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What the capture knows about the frames it gets.
struct Frames {
    info: VideoInfoRaw,
    /// `None` when the GPU can't read shared memory directly.
    mapped: Option<Mapped>,
    /// How the last frame came.
    handover: Option<Handover>,
    /// Set once frames could not be read where gamescope drew them.
    refused: bool,
}

fn run(
    node: u32,
    format: Format,
    feed: &Arc<Feed>,
    quitting: pw::channel::Receiver<()>,
) -> Result<()> {
    pw::init();
    let main = pw::main_loop::MainLoopRc::new(None)?;
    let _quitting = quitting.attach(main.loop_(), {
        let main = main.clone();
        move |()| main.quit()
    });
    let context = pw::context::ContextRc::new(&main, None)?;
    let core = context
        .connect_rc(None)
        .context("could not reach PipeWire")?;
    let stream = StreamBox::new(
        &core,
        "rubylight-capture",
        properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
            *pw::keys::NODE_DONT_RECONNECT => "true",
        },
    )?;
    let mapped = feed.mapped().inspect_err(slower).ok();
    let wanted: &[Handover] = match mapped {
        Some(_) => &[Handover::Direct, Handover::Copied],
        None => &[Handover::Copied],
    };
    let _listener = stream
        .add_local_listener_with_user_data(Frames {
            info: VideoInfoRaw::new(),
            mapped,
            handover: None,
            refused: false,
        })
        .state_changed({
            let (feed, main) = (feed.clone(), main.clone());
            move |_, _, old, new| {
                tracing::info!(?old, ?new, "capture state");
                let reason = match new {
                    StreamState::Error(error) => error,
                    StreamState::Unconnected => "the game's picture is gone".to_owned(),
                    _ => return,
                };
                feed.close(reason);
                main.quit();
            }
        })
        .param_changed(|_, Frames { info, .. }, id, param| {
            if let Some(param) = param.filter(|_| id == ParamType::Format.as_raw()) {
                match info.parse(param) {
                    Ok(_) => tracing::info!(
                        size = ?info.size(),
                        format = ?info.format(),
                        "capture format"
                    ),
                    Err(error) => tracing::error!(?error, "unreadable capture format"),
                }
            }
        })
        .process({
            let (feed, main) = (feed.clone(), main.clone());
            move |stream, frames| {
                // Only the newest of the waiting frames matters.
                let mut newest = None;
                while let Some(buffer) = stream.dequeue_buffer() {
                    newest = Some(buffer);
                }
                let Some(mut buffer) = newest else { return };
                if let Err(error) = take(&feed, format, stream, frames, buffer.datas_mut()) {
                    feed.close(format!("{error:#}"));
                    main.quit();
                }
            }
        })
        .register()?;
    let formats = wanted
        .iter()
        .map(|handover| serialize(format.object(*handover)))
        .collect::<Result<Vec<_>>>()?;
    let mut params = formats
        .iter()
        .map(|bytes| Pod::from_bytes(bytes).context("invalid capture format"))
        .collect::<Result<Vec<_>>>()?;
    stream.connect(
        Direction::Input,
        Some(node),
        StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
        &mut params,
    )?;
    main.run();
    Ok(())
}

/// Says why frames take longer to reach the GPU than they could.
fn slower(error: &anyhow::Error) {
    tracing::warn!("copying each frame more often than needed, which adds delay: {error:#}");
}

/// Asks for copied frames from now on.
fn ask_for_copies(stream: &Stream, format: Format) -> Result<()> {
    let bytes = serialize(format.object(Handover::Copied))?;
    let pod = Pod::from_bytes(&bytes).context("invalid capture format")?;
    stream
        .update_params(&mut [pod])
        .context("could not ask for copied frames")
}

/// Puts a frame in video memory from where gamescope drew it.
fn take_direct(
    feed: &Feed,
    captured: Instant,
    mapped: Option<&mut Mapped>,
    data: &Data,
    (offset, stride): (usize, usize),
    rows: u32,
) -> Result<()> {
    // gamescope counts whole rows.
    let length = stride * rows as usize;
    let mapped = mapped.context("the GPU can't read it")?;
    // SAFETY: PipeWire keeps the descriptor open while the buffer is here.
    let descriptor = unsafe { BorrowedFd::borrow_raw(data.fd()) };
    let frame = mapped
        .view(descriptor, Memory::Graphics, offset + length)?
        .get(offset..)
        .context("a frame outside its memory")?;
    feed.store(captured, |surface| surface.upload(frame, stride))
}

fn take(
    feed: &Feed,
    format: Format,
    stream: &Stream,
    frames: &mut Frames,
    datas: &mut [Data],
) -> Result<()> {
    let captured = Instant::now();
    let Frames {
        info,
        mapped,
        handover,
        refused,
    } = frames;
    let size = info.size();
    ensure!(
        info.format() == VideoFormat::BGRx
            && (size.width, size.height) == (format.width, format.height),
        "the game's picture is {}x{} {:?}, not what was asked for",
        size.width,
        size.height,
        info.format()
    );
    let data = datas.first_mut().context("a frame without data")?;
    let chunk = data.chunk();
    let (offset, length, stride) = (
        chunk.offset() as usize,
        chunk.size() as usize,
        usize::try_from(chunk.stride()).context("a frame stored upside down")?,
    );
    if length == 0 {
        return Ok(());
    }
    let came = if data.type_() == DataType::DmaBuf {
        Handover::Direct
    } else {
        Handover::Copied
    };
    if handover.replace(came) != Some(came) {
        tracing::info!(handover = ?came, "capture memory");
        if came == Handover::Copied && !*refused {
            slower(&anyhow!("gamescope does not share the memory it draws in"));
        }
    }
    if came == Handover::Direct {
        // The last ones before gamescope switches to copies.
        if *refused {
            return Ok(());
        }
        let place = (offset, stride);
        let Err(error) = take_direct(feed, captured, mapped.as_mut(), data, place, size.height)
        else {
            return Ok(());
        };
        slower(&error.context("could not read a frame where gamescope drew it"));
        *refused = true;
        return ask_for_copies(stream, format);
    }
    if let Some(memory) = mapped
        && data.type_() == DataType::MemFd
        && data.as_raw().mapoffset == 0
    {
        // SAFETY: PipeWire keeps the descriptor open while the buffer is here.
        let descriptor = unsafe { BorrowedFd::borrow_raw(data.fd()) };
        match memory.view(descriptor, Memory::Shared, offset + length) {
            Ok(frame) => {
                let frame = frame.get(offset..).context("a frame outside its memory")?;
                return feed.store(captured, |surface| surface.upload(frame, stride));
            }
            Err(error) => {
                slower(&error);
                *mapped = None;
            }
        }
    }
    let frame = data
        .data()
        .context("the game's picture is not in shared memory")?
        .get(offset..)
        .context("a frame outside its memory")?;
    feed.store(captured, |surface| surface.upload(frame, stride))
}
