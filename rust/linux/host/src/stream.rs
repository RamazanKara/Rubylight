//! What is streamed: the running app, and the sessions that show it, one for each device.

use crate::{
    app::SharedApp,
    audio,
    awake::Awake,
    control,
    frames::VIEWERS,
    input::Input,
    lock,
    media::{self, Media, Ping},
    scale::Fit,
    video::{self, Figures, Viewer},
};
use anyhow::{Context, Result, ensure};
use butterpollo_media_policy::{packet::ReplayWindow, rtsp::Negotiated};
use std::{
    net::{IpAddr, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// How long a client has from `/launch` to the start of its stream.
const PENDING: Duration = Duration::from_secs(30);

/// The ports of a stream, at the distances from the HTTP port that clients are used to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ports {
    pub(crate) video: u16,
    pub(crate) control: u16,
    pub(crate) audio: u16,
}

impl Ports {
    /// The ports of the session in each place. The first are where clients expect them; they
    /// are told of the others over RTSP.
    pub(crate) fn after(http: u16) -> Option<[Self; VIEWERS]> {
        let first = http.checked_add(9)?;
        // All of them lie before the RTSP port.
        rtsp_port(http)?;
        Some(std::array::from_fn(|place| {
            let video = first + 3 * place as u16;
            Self {
                video,
                control: video + 1,
                audio: video + 2,
            }
        }))
    }
}

/// Where clients ask for their streams.
pub(crate) fn rtsp_port(http: u16) -> Option<u16> {
    http.checked_add(21)
}

const _: () = assert!(
    9 + 3 * VIEWERS <= 21,
    "the stream ports reach the RTSP port"
);

/// The running app and its sessions. Locked only briefly, never while something starts or ends.
#[derive(Default)]
pub(crate) struct State {
    pub(crate) app: Option<SharedApp>,
    pub(crate) sessions: [Option<Arc<Session>>; VIEWERS],
    /// Ends the sessions of the last app, which still have their ports.
    pub(crate) ending: Option<JoinHandle<()>>,
}

impl State {
    /// Where `device`'s new session goes: in place of its last one, or else where there is
    /// none or one that is over.
    pub(crate) fn place(&self, device: &str) -> Option<usize> {
        let find =
            |wanted: &dyn Fn(&Option<Arc<Session>>) -> bool| self.sessions.iter().position(wanted);
        find(&|session| session.as_ref().is_some_and(|s| s.device == device))
            .or_else(|| find(&Option::is_none))
            .or_else(|| find(&|session| session.as_ref().is_some_and(|s| !s.alive())))
    }
}

struct Sockets {
    video: UdpSocket,
    audio: UdpSocket,
    control: UdpSocket,
}

/// One client's stream, from `/launch` or `/resume` on.
pub(crate) struct Session {
    pub(crate) key: [u8; 16],
    pub(crate) key_id: u32,
    /// The client's address group; its other connections must come from there.
    pub(crate) peer: IpAddr,
    /// Repeated by the client on its control connection.
    pub(crate) connect_data: u32,
    pub(crate) ping: Ping,
    pub(crate) app: SharedApp,
    /// The paired device it is for.
    pub(crate) device: String,
    pub(crate) ports: Ports,
    pub(crate) rtsp: Mutex<RtspCounters>,
    pub(crate) negotiated: Mutex<Option<Negotiated>>,
    /// How it went lately, once known.
    pub(crate) figures: Arc<Mutex<Option<Figures>>>,
    pub(crate) created: Instant,
    sockets: Mutex<Option<Sockets>>,
    stop: Arc<AtomicBool>,
    started: AtomicBool,
    playing: Mutex<Option<JoinHandle<()>>>,
}

pub(crate) struct RtspCounters {
    pub(crate) received: ReplayWindow,
    pub(crate) sent: u32,
}

/// Ends the stream however the part that holds this ends.
struct StopOnDrop<'a>(&'a AtomicBool);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Session {
    pub(crate) fn new(
        (key, key_id): ([u8; 16], u32),
        peer: IpAddr,
        app: SharedApp,
        device: String,
        bind: IpAddr,
        ports: Ports,
    ) -> Result<Self> {
        let random = butterpollo_crypto::crypto::random::<4>();
        // The client sends it back as text.
        let mut ping = Ping::default();
        hex::encode_to_slice(butterpollo_crypto::crypto::random::<8>(), &mut ping)?;
        Ok(Self {
            key,
            key_id,
            peer,
            connect_data: u32::from_le_bytes(random),
            ping,
            app,
            device,
            ports,
            rtsp: Mutex::new(RtspCounters {
                received: ReplayWindow::default(),
                sent: 0,
            }),
            negotiated: Mutex::default(),
            figures: Arc::default(),
            created: Instant::now(),
            sockets: Mutex::new(Some(Sockets {
                video: media::bind(bind, ports.video).context("video port")?,
                audio: media::bind(bind, ports.audio).context("sound port")?,
                control: media::bind(bind, ports.control).context("control port")?,
            })),
            stop: Arc::default(),
            started: AtomicBool::new(false),
            playing: Mutex::default(),
        })
    }

    /// Whether the client may still set the stream up or is being streamed to.
    pub(crate) fn alive(&self) -> bool {
        // Never waits for `play`, which may take long.
        !self.stop.load(Ordering::Relaxed)
            && (self.started.load(Ordering::Relaxed) || self.created.elapsed() < PENDING)
    }

    /// Starts sending. Asking again changes nothing.
    pub(crate) fn play(&self) -> Result<()> {
        let mut playing = lock(&self.playing);
        if playing.is_some() {
            return Ok(());
        }
        let stream = lock(&self.negotiated)
            .clone()
            .context("the client did not say what to send")?;
        ensure!(self.app.runs(), "the app has ended");
        let viewer = Viewer::new(self.app.picture()?)?;
        let input = Input::new(
            &self.app.input,
            Fit::new(
                (self.app.mode.width, self.app.mode.height),
                (stream.width, stream.height),
            )?,
        )?;
        let sockets = lock(&self.sockets).take().context("already streamed")?;
        tracing::info!(
            width = stream.width,
            height = stream.height,
            fps_millihz = stream.fps_millihz(),
            kbps = stream.bitrate_kbps,
            codec = if stream.codec == 1 { "HEVC" } else { "H.264" },
            channels = stream.audio_channels,
            "stream starts"
        );
        let streaming = Streaming {
            stream,
            key: self.key,
            key_id: self.key_id,
            connect_data: self.connect_data,
            video: Media::new(sockets.video, self.ping),
            audio: Media::new(sockets.audio, self.ping),
            control: sockets.control,
            app: self.app.clone(),
            stop: self.stop.clone(),
            figures: self.figures.clone(),
            viewer,
            input,
        };
        *playing = Some(
            std::thread::Builder::new()
                .name("control".to_owned())
                .spawn(move || streaming.run())?,
        );
        self.started.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// Ends the stream and waits until its ports are free again.
    pub(crate) fn end(&self) {
        self.stop.store(true, Ordering::Relaxed);
        lock(&self.sockets).take();
        let playing = lock(&self.playing).take();
        if playing.is_some_and(|stream| stream.join().is_err()) {
            tracing::error!("the stream failed unexpectedly");
        }
    }
}

struct Streaming {
    stream: Negotiated,
    key: [u8; 16],
    key_id: u32,
    connect_data: u32,
    video: Media,
    audio: Media,
    control: UdpSocket,
    app: SharedApp,
    stop: Arc<AtomicBool>,
    figures: Arc<Mutex<Option<Figures>>>,
    viewer: Viewer,
    input: Input,
}

impl Streaming {
    fn run(self) {
        let (stream, stop) = (&self.stream, &*self.stop);
        let _stop = StopOnDrop(stop);
        let (viewer, app, figures) = (&self.viewer, &self.app, &*self.figures);
        let _awake = Awake::new()
            .inspect_err(|error| tracing::warn!("this PC may suspend while streaming: {error:#}"));
        let (video, audio) = (self.video, self.audio);
        let part = |name: &str, result: Result<()>| {
            if let Err(error) = result {
                tracing::error!("the {name} ended the stream: {error:#}");
            }
        };
        std::thread::scope(|scope| {
            let _stop = StopOnDrop(stop);
            let videos = std::thread::Builder::new().name("video".to_owned());
            let sounds = std::thread::Builder::new().name("audio".to_owned());
            let started = videos
                .spawn_scoped(scope, move || {
                    let _stop = StopOnDrop(stop);
                    part(
                        "video",
                        video::run(stream, self.key, viewer, video, figures, stop),
                    );
                })
                .and_then(|_| {
                    sounds.spawn_scoped(scope, move || {
                        let _stop = StopOnDrop(stop);
                        part(
                            "sound",
                            audio::run(&app.sink, stream, self.key, self.key_id, audio, stop),
                        );
                    })
                });
            let result = started.map_err(Into::into).and_then(|_| {
                control::run(
                    self.control,
                    &self.key,
                    self.connect_data,
                    viewer,
                    self.input,
                    stop,
                )
            });
            part("control connection", result);
        });
        tracing::info!("stream ended");
    }
}
