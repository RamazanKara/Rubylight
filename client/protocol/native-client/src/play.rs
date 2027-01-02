//! Play uses its own lifetime: hiding a PC page cannot tear down a stream.
//! Dispatch is a one-way boundary. Only an unanswered connection attempt can
//! authorize the caller's automatic Moonlight fallback.

mod desktop;
mod failure;
mod goodbye;
mod input;
mod microphone;
mod motors;
pub use input::Driver;
mod pipeline;
mod rate;
mod roam;
pub use roam::Route;
mod setup;
mod socket;
use super::{CONNECT, addresses, greet, identity, route};
use failure::Cause;
use goodbye::Exit;
use nightjar_engine::{
    http::{Client, page::Peer, transport},
    session::error,
};
pub use pipeline::{Playback, Source, Started};
use rubylight_native::{
    Connection, Identity, Request, Stream, client_config, endpoint,
    quinn::Endpoint,
    wire::{
        self,
        datagram::kind,
        hello::{ClientHello, CodecOffer, HostHello, role, samples},
        picture::chroma,
        record::{self, Urgent},
        stream::{close, method},
    },
};
use rubylight_native_api::stream::{
    Answer, Attachment, Launch, MAX_REQUEST, Plan, PlanRequest, Refusal,
};
use socket::{Open, Sockets};
use std::{
    io,
    net::{SocketAddr, UdpSocket},
    sync::{
        Arc, Mutex, OnceLock, RwLock,
        atomic::{AtomicU16, AtomicU32, Ordering},
        mpsc,
    },
    time::Duration,
};
use tokio::{runtime::Builder, sync::watch, time::timeout};

#[derive(Debug)]
pub enum Failure {
    /// Before dispatch only.
    Offline,
    Connection(error::NativeFailure),
    Invalid,
    Refused(u16, Box<Refusal>),
    /// Lost answer. Never repeat a change, even over another protocol.
    Unknown,
    Stale,
}

pub(crate) fn speakers_only_plan(plan: &Plan) -> bool {
    plan.pictures.is_empty() && !plan.microphone && plan.sounds.len() == 1
}

fn offer(plan: &Plan) -> Result<ClientHello, Failure> {
    if microphone::only(plan) {
        let (ciphers, fastest) = rubylight_wire::native_media::ciphers();
        return Ok(ClientHello {
            version: wire::VERSION,
            role: role::MICROPHONE,
            ciphers,
            fastest,
            kinds: vec![kind::CLOCK, kind::FEEDBACK, kind::PATH],
            ..Default::default()
        });
    }
    if speakers_only_plan(plan) {
        let (ciphers, fastest) = rubylight_wire::native_media::ciphers();
        return Ok(ClientHello {
            version: wire::VERSION,
            role: role::SPEAKERS,
            ciphers,
            fastest,
            sound_tracks: 1,
            kinds: vec![kind::SOUND, kind::CLOCK, kind::FEEDBACK, kind::PATH],
            ..Default::default()
        });
    }
    let ([p], [_]) = (&plan.pictures[..], &plan.sounds[..]) else {
        return Err(Failure::Invalid);
    };
    let (ciphers, fastest) = rubylight_wire::native_media::ciphers();
    let mut flags = if p.bits == 10 { samples::BITS_10 } else { 0 };
    flags |= match p.chroma {
        chroma::YUV444 => samples::YUV444,
        chroma::PACKED444 => samples::PACKED444,
        chroma::YUV420 => 0,
        _ => return Err(Failure::Invalid),
    };
    let rate = u64::from(p.width) * u64::from(p.height) * u64::from(p.rate_millihz);
    Ok(ClientHello {
        version: wire::VERSION,
        role: role::PLAY,
        ciphers,
        fastest,
        picture_tracks: 1,
        sound_tracks: 1,
        codecs: vec![CodecOffer {
            codec: p.codec,
            samples: flags,
            hdr: p.hdr,
            width: p.width,
            height: p.height,
            rate: rate
                .div_ceil(1_000_000)
                .try_into()
                .map_err(|_| Failure::Invalid)?,
            flags: 0,
        }],
        kinds: vec![
            kind::PICTURE,
            kind::PARITY,
            kind::BESIDE,
            kind::SOUND,
            kind::CLOCK,
            kind::FEEDBACK,
            kind::HAPTICS,
            kind::PATH,
        ],
        ..Default::default()
    })
}

struct Dial {
    peer: Arc<Peer>,
    device: Identity,
}

impl Dial {
    async fn connect(&self, plan: &Plan) -> Result<Open, Failure> {
        let list = timeout(CONNECT, addresses(&self.peer))
            .await
            .map_err(|_| Failure::Offline)?
            .map_err(Cause::dial)?;
        self.connect_to(plan, list).await
    }

    async fn connect_to(&self, plan: &Plan, list: Vec<SocketAddr>) -> Result<Open, Failure> {
        let hello = offer(plan)?;
        let device = Identity {
            certificate: self.device.certificate.clone(),
            key: self.device.key.clone_key(),
        };
        let config = client_config(
            device,
            Some(&self.peer.pin),
            rubylight_wire::aead_media::current_target_prefers_chacha20(),
        )
        .map_err(|_| Failure::Invalid)?;
        timeout(CONNECT, async {
            let mut list = list.into_iter();
            let mut tasks = tokio::task::JoinSet::<io::Result<Open>>::new();
            let mut next = tokio::time::Instant::now();

            loop {
                tokio::select! {
                    result = tasks.join_next(), if !tasks.is_empty() => {
                        match result.unwrap().map_err(|_| Failure::Invalid)? {
                            Ok(open) => return Ok(open),
                            Err(err) => {
                                match Cause::dial(err) {
                                    Failure::Offline => next = tokio::time::Instant::now(),
                                    other => return Err(other),
                                }
                            }
                        }
                    }
                    _ = tokio::time::sleep_until(next), if list.len() > 0 => {
                        let (peer, addr, config, hello) = (self.peer.clone(), list.next().unwrap(), config.clone(), hello.clone());
                        tasks.spawn(async move { socket::open(&peer, addr, config, hello).await });
                        next = tokio::time::Instant::now() + transport::HAPPY_EYEBALLS_DELAY;
                    }
                    else => return Err(Failure::Offline),
                }
            }
        }).await.map_err(|_| Failure::Offline)?
    }
}

async fn change(
    conn: &Connection,
    method: u16,
    json: serde_json::Result<Vec<u8>>,
) -> Result<Vec<u8>, Failure> {
    let json = json.map_err(|_| Failure::Invalid)?;
    if json.len() > MAX_REQUEST {
        return Err(Failure::Invalid);
    }
    let request = Request {
        method,
        json,
        operation: route::operation("POST").ok_or(Failure::Invalid)?,
        body: vec![],
    };
    let answer = timeout(Duration::from_secs(120), conn.request(&request, 0))
        .await
        .map_err(|_| Failure::Unknown)?
        .map_err(|e| match Cause::stream(&e) {
            Cause::Rejected(reason) => Failure::Connection(reason),
            _ => Failure::Unknown,
        })?;
    if answer.status != 200 {
        let refusal = serde_json::from_slice(&answer.json).map_err(|_| Failure::Invalid)?;
        return Err(Failure::Refused(answer.status, refusal));
    }
    Ok(answer.json)
}

fn validate(
    bytes: &[u8],
    run: [u8; 16],
    desired: &Plan,
    old: Option<Attachment>,
) -> Result<Answer, Failure> {
    let answer: Answer = serde_json::from_slice(bytes).map_err(|_| Failure::Invalid)?;
    let a = answer.attachment;
    if a.run != run
        || a.id == 0
        || a.session == 0
        || answer.plan.revision == 0
        || old.is_some_and(|o| {
            o.run != a.run || o.session != a.session || o.owner_revision != a.owner_revision
        })
    {
        return Err(Failure::Stale);
    }
    if answer.tracks.microphone.is_some_and(|t| {
        t.id == 0
            || t.epoch == 0
            || answer.tracks.pictures.iter().any(|p| p.track.id == t.id)
            || answer.tracks.sounds.iter().any(|s| s.track.id == t.id)
    }) {
        return Err(Failure::Invalid);
    }
    if microphone::only(desired) {
        if !microphone::only(&answer.plan)
            || !answer.tracks.pictures.is_empty()
            || !answer.tracks.sounds.is_empty()
            || answer.tracks.microphone.is_none()
        {
            return Err(Failure::Invalid);
        }
        return Ok(answer);
    }
    if speakers_only_plan(desired) {
        let ([s], [audio], [mix]) = (
            &answer.plan.sounds[..],
            &answer.tracks.sounds[..],
            &desired.sounds[..],
        ) else {
            return Err(Failure::Invalid);
        };
        if !answer.plan.pictures.is_empty()
            || !answer.tracks.pictures.is_empty()
            || answer.plan.microphone
            || answer.tracks.microphone.is_some()
            || audio.entry != s.id
            || s.id != mix.id
            || audio.track.id == 0
            || s != mix
        {
            return Err(Failure::Invalid);
        }
        return Ok(answer);
    }
    let ([p], [s], [video], [audio]) = (
        &answer.plan.pictures[..],
        &answer.plan.sounds[..],
        &answer.tracks.pictures[..],
        &answer.tracks.sounds[..],
    ) else {
        return Err(Failure::Invalid);
    };
    let ([want], [mix]) = (&desired.pictures[..], &desired.sounds[..]) else {
        return Err(Failure::Invalid);
    };
    if video.entry != p.id
        || audio.entry != s.id
        || p.id != want.id
        || s.id != mix.id
        || video.track.id == 0
        || audio.track.id == 0
        || audio.track.id == video.track.id
        || p.codec != want.codec
        || p.bits != want.bits
        || p.chroma != want.chroma
        || p.hdr != want.hdr
        || p.source != want.source
        || p.width != want.width
        || p.height != want.height
        || p.width == 0
        || p.height == 0
        || p.rate_millihz == 0
        || p.rate_millihz > want.rate_millihz
        || (p.invalidation && !want.invalidation)
        || s != mix
        || answer.plan.microphone != desired.microphone
        || answer.tracks.microphone.is_some() != desired.microphone
    {
        return Err(Failure::Invalid);
    }
    Ok(answer)
}

struct Active {
    /// Negotiated track identities and decoder setup live for the attachment.
    pub answer: Answer,
    // PLAN can change only the picture bitrate and plan revision. Publish
    // them together without replacing the receiver, clock or input state.
    rate: Mutex<Option<(u64, u32)>>,
    pub sockets: Arc<Sockets>,
    pub connection: Connection,
    pub video_epoch: AtomicU16,
    pub audio_epoch_format: AtomicU32,
    audio_report: Mutex<Option<wire::feedback::TrackState>>,
    hdr: Mutex<(bool, Option<nightjar_engine::control::HdrMetadata>)>,
}

impl Active {
    fn snapshot(&self) -> Answer {
        let mut answer = self.answer.clone();
        if let Some((revision, kbps)) = *self.rate.lock().unwrap() {
            answer.plan.revision = revision;
            if let Some(picture) = answer.plan.pictures.first_mut() {
                picture.bitrate_kbps = kbps;
            }
        }
        answer
    }

    fn concerns(&self, what: u8, id: u32) -> bool {
        match what {
            record::target::DEVICE => id == 0,
            record::target::ATTACHMENT => id == self.answer.attachment.id,
            record::target::TRACK => self
                .answer
                .tracks
                .pictures
                .iter()
                .map(|p| p.track)
                .chain(self.answer.tracks.sounds.iter().map(|s| s.track))
                .chain(self.answer.tracks.microphone)
                .any(|t| u32::from(t.id) == id),
            _ => false,
        }
    }

    fn new(connection: Connection, sockets: Arc<Sockets>, answer: Answer) -> Arc<Self> {
        let video = answer.tracks.pictures.first();
        let audio = answer.tracks.sounds.first();
        Arc::new(Self {
            video_epoch: AtomicU16::new(video.map_or(0, |p| p.track.epoch)),
            rate: Mutex::new(None),
            audio_report: Mutex::new(None),
            hdr: Mutex::new((false, None)),
            audio_epoch_format: AtomicU32::new(
                audio.map_or(0, |a| sound_id(a.track.epoch, a.format)),
            ),
            answer,
            sockets,
            connection,
        })
    }
}

fn sound_id(epoch: u16, format: u8) -> u32 {
    (u32::from(epoch) << 8) | u32::from(format)
}

#[derive(Clone, Copy, Default)]
struct Extensions {
    access_notice: bool,
    launch_curtain: bool,
    running_game: bool,
    guests_changed: bool,
    session_switch: bool,
}

struct Live {
    pub active: RwLock<Arc<Active>>,
    termination: OnceLock<i32>,
    input: input::Signal,
    roam: roam::Watch,
    shared: OnceLock<std::sync::Weak<nightjar_engine::session::Shared>>,
    clock_sync_seq: AtomicU32,
    rate_change: bool,
    clipboard: bool,
    extensions: Extensions,
}

impl Live {
    pub fn current(&self) -> Arc<Active> {
        self.active.read().unwrap().clone()
    }
}

/// A launch that has an answer. The control task ends when its one owner drops it.
pub struct Play {
    live: Arc<Live>,
    paused: watch::Sender<bool>,
    plans: tokio::sync::mpsc::Sender<Change>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Play {
    pub fn start<P>(client: &Client<P>, mut launch: Launch) -> Result<Self, Failure> {
        let peer = client
            .page_peer()
            .filter(|p| !p.second)
            .ok_or(Failure::Invalid)?;
        let dial = Dial {
            peer: Arc::new(peer),
            device: identity(client.identity().ok_or(Failure::Invalid)?),
        };
        let (ready, wait) = mpsc::sync_channel(1);
        let (paused, pause) = watch::channel(false);
        let (plans, requests) = tokio::sync::mpsc::channel(1);
        let (stop, stopping) = tokio::sync::oneshot::channel();
        let worker = std::thread::Builder::new()
            .name("native-play".into())
            .spawn(move || {
                let Ok(runtime) = Builder::new_current_thread().enable_all().build() else {
                    return;
                };
                let goodbye = runtime.block_on(async move {
                    let started = async {
                        let open = dial.connect(&launch.plan).await?;
                        if launch.plan.microphone && !open.hello.kinds.contains(&kind::MICROPHONE) {
                            return Err(Failure::Invalid);
                        }
                        launch.options.receive_kib = open.kib;
                        let bytes = change(
                            &open.connection,
                            method::LAUNCH,
                            serde_json::to_vec(&launch),
                        )
                        .await?;
                        let answer = validate(&bytes, open.hello.run, &launch.plan, None)?;
                        let live = Arc::new(Live {
                            active: RwLock::new(Active::new(
                                open.connection.clone(),
                                open.sockets.clone(),
                                answer,
                            )),
                            termination: OnceLock::new(),
                            input: Default::default(),
                            roam: Default::default(),
                            shared: Default::default(),
                            clock_sync_seq: AtomicU32::new(1),
                            clipboard: launch.options.clipboard_sync,
                            rate_change: launch.options.rate_change == Some(true),
                            extensions: Extensions {
                                access_notice: launch.options.access_notice,
                                launch_curtain: launch.options.launch_curtain,
                                running_game: launch.options.running_game,
                                guests_changed: launch.options.guests_changed,
                                session_switch: launch.options.session_switch,
                            },
                        });
                        Ok((open, live))
                    }
                    .await;
                    match started {
                        Ok((open, live)) => {
                            let exit =
                                drive(dial, open, &live, pause, requests, stopping, ready).await;
                            let reason = exit.reason();
                            let latest = live.current();
                            latest.sockets.stop();
                            let _ = live.termination.set(reason);
                            latest.sockets.wake_readers();
                            live.input.wake();
                            if (microphone::only(&latest.answer.plan)
                                || speakers_only_plan(&latest.answer.plan))
                                && let Some(session) = live.listener()
                            {
                                session.terminate(reason);
                            }
                            Some(exit)
                        }
                        Err(error) => {
                            let _ = ready.send(Err(error));
                            None
                        }
                    }
                });
                goodbye::finish(runtime, goodbye);
            })
            .map_err(|_| Failure::Invalid)?;
        Ok(Self {
            live: wait.recv().map_err(|_| Failure::Unknown)??,
            paused,
            plans,
            stop: Some(stop),
            worker: Some(worker),
        })
    }

    /// Request END before waiting for a worker or entering a decoder driver.
    /// Even a stalled control loop cannot hold up the media stop signals.
    pub fn begin_stop(&mut self) {
        let Some(stop) = self.stop.take() else { return };
        if let Some(session) = self.live.listener() {
            session.stopping.store(true, Ordering::SeqCst);
        }
        let _ = stop.send(());
    }

    /// Join the control worker after signalling all readers. Network-only
    /// close work may continue after the control thread returns.
    pub fn join_control(&mut self, deadline: std::time::Instant) {
        let Some(worker) = self.worker.take() else {
            return;
        };
        let _ = nightjar_engine::session::shared::join_bounded(
            worker,
            "native-play",
            deadline,
            &|line| {
                if let Some(session) = self.live.listener() {
                    session.warn(line);
                } else {
                    eprintln!("nightjar: {line}");
                }
            },
        );
    }

    pub fn speakers_only(&self) -> bool {
        speakers_only_plan(&self.live.current().answer.plan)
    }
    pub fn wake_readers(&self) {
        self.live.current().sockets.wake_readers();
    }
    pub fn ended(&self) -> bool {
        self.live.termination.get().is_some()
    }
    pub fn answer(&self) -> Answer {
        self.live.current().snapshot()
    }
    /// Only the proven picture port can carry additional connections on
    /// a hole-punched path.
    pub fn set_punched(&self, punched: bool) {
        self.live.current().sockets.route.set_punched(punched);
    }
    pub fn remote_address(&self) -> SocketAddr {
        self.live.current().connection.remote_address()
    }
    pub fn hdr(&self) -> (bool, Option<nightjar_engine::control::HdrMetadata>) {
        *self.live.current().hdr.lock().unwrap()
    }
    pub fn rtt(&self) -> Duration {
        self.live.current().connection.rtt()
    }
    pub fn capture_clock_probe(&self, client_us: u64) -> io::Result<()> {
        self.live
            .current()
            .sockets
            .clock_probe(nightjar_engine::session::now_us(), Some(client_us))
    }
    pub fn clock_sync_probe(&self, client_us: u64) -> io::Result<u32> {
        let sequence = self.live.clock_sync_seq.fetch_add(1, Ordering::Relaxed);
        self.live.current().sockets.clock_sync_probe(
            nightjar_engine::session::now_us(),
            client_us,
            sequence,
        )?;
        Ok(sequence)
    }
    pub fn pause(&self, paused: bool) {
        if !self.microphone_only() && !self.speakers_only() {
            self.paused.send_replace(paused);
        }
    }
}

impl Drop for Play {
    fn drop(&mut self) {
        self.begin_stop();
        self.join_control(std::time::Instant::now() + Duration::from_millis(200));
    }
}

type Change = (
    rubylight_protocol::rate_change::RateChangeRequest,
    Arc<nightjar_engine::session::Shared>,
);

// Once a RESUME has left, its answer may already own the stream. Give
// that one exchange a short chance to identify which attachment to end.
const RETURN_ON_STOP: Duration = Duration::from_millis(150);

async fn drive(
    dial: Dial,
    mut open: Open,
    live: &Arc<Live>,
    mut pause: watch::Receiver<bool>,
    mut plans: tokio::sync::mpsc::Receiver<Change>,
    mut stop: tokio::sync::oneshot::Receiver<()>,
    ready: mpsc::SyncSender<Result<Arc<Live>, Failure>>,
) -> Exit {
    let mut ready = Some(ready);
    loop {
        let files = super::file::register(
            dial.peer.clone(),
            Some((open.sockets.route.clone(), open.sockets.files.clone())),
            open.config.clone(),
            &open.connection,
            open.hello.run,
        );
        if let Some(ready) = ready.take() {
            let _ = ready.send(Ok(live.clone()));
        }
        let Ok((mut reader, mut writer)) = open.urgent.split_urgent() else {
            return Exit::Peer(error::HOST_FAILED);
        };
        let mut buf = vec![];
        let (reject, mut rejections) = tokio::sync::mpsc::channel(8);
        let listen = async {
            loop {
                let incoming = reader.read_record(&mut buf).await?;
                let active = live.current();
                match Urgent::decode(incoming) {
                    Some(Urgent::MotorZero {
                        controller,
                        generation,
                        counter,
                    }) => active.haptics(
                        live,
                        wire::datagram::Haptics {
                            controller,
                            generation,
                            counter,
                            what: wire::datagram::haptic::LEVELS,
                            bytes: &[0; 8],
                        },
                    ),
                    Some(Urgent::Message(m))
                        if !m.action
                            && m.scope == 0
                            && m.epoch == 0
                            && m.id == rubylight_protocol::access::ACCESS_UPDATE_MESSAGE_TYPE =>
                    {
                        if live.extensions.access_notice
                            && let Some(notice) =
                                rubylight_protocol::access::Notice::decode(m.payload)
                        {
                            if let Some(shared) = live.listener()
                                && !shared.stopping.load(Ordering::Acquire)
                            {
                                shared.listener.control_event(
                                    nightjar_engine::control::ControlEvent::AccessNotice(notice),
                                );
                            }
                            if notice == rubylight_protocol::access::Notice::Ended {
                                return Ok::<_, io::Error>(error::GRACEFUL);
                            }
                        }
                    }
                    Some(Urgent::Message(m)) if !m.action => live.pad_message(m),
                    Some(Urgent::Message(m)) if m.action => reject
                        .try_send(incoming.kind)
                        .map_err(|_| io::ErrorKind::InvalidData)?,
                    Some(Urgent::FocusLost { lease }) => live.input.lost(lease),
                    Some(Urgent::Revoke { what, id, .. } | Urgent::Stop { what, id })
                        if active.concerns(what, id) =>
                    {
                        return Ok::<_, io::Error>(error::GRACEFUL);
                    }
                    Some(Urgent::TrackEnded { track, reason })
                        if active.concerns(record::target::TRACK, track.into()) =>
                    {
                        return Ok(
                            if reason == record::reason::SESSION_SWITCH
                                && live.extensions.session_switch
                            {
                                nightjar_engine::control::model::termination::SESSION_SWITCH
                            } else if reason == record::reason::ENCODER {
                                error::HOST_FAILED
                            } else {
                                error::GRACEFUL
                            },
                        );
                    }
                    Some(
                        Urgent::TrackReady {
                            track,
                            epoch,
                            format,
                            ..
                        }
                        | Urgent::TrackChanged {
                            track,
                            epoch,
                            format,
                            ..
                        },
                    ) => {
                        if active
                            .answer
                            .tracks
                            .pictures
                            .first()
                            .is_some_and(|p| track == p.track.id)
                        {
                            active.video_epoch.store(epoch, Ordering::Release);
                        } else if active
                            .answer
                            .tracks
                            .sounds
                            .first()
                            .is_some_and(|s| track == s.track.id)
                        {
                            active
                                .audio_epoch_format
                                .store(sound_id(epoch, format), Ordering::Release);
                        }
                    }
                    None if incoming.kind & record::ACTION != 0 => {
                        reject
                            .try_send(incoming.kind)
                            .map_err(|_| io::ErrorKind::InvalidData)?
                    }
                    _ => {}
                }
            }
        };
        let paused = pause.clone();
        let command = async {
            if *pause.borrow() {
                pause.mark_changed();
            }
            loop {
                tokio::select! {
                    updated = pause.changed() => {
                        if updated.is_err() { return Ok::<(), io::Error>(()); }
                        let mut out = vec![];
                        let Some(picture)=live.current().answer.tracks.pictures.first().copied() else{continue};
                        Urgent::TrackPause { track:picture.track.id, paused:*pause.borrow_and_update() }.encode_into(&mut out);
                        writer.write_record(&out).await?;
                    }
                    Some(kind) = rejections.recv() => {
                        let mut out = vec![];
                        Urgent::Refused { kind, reason:record::reason::UNKNOWN }.encode_into(&mut out);
                        writer.write_record(&out).await?;
                    }
                }
            }
        };
        let planning = async {
            while let Some((request, session)) = plans.recv().await {
                rate::change(&live.current(), request, &session).await;
            }
        };
        // A takeover, a refusal or a deliberate stop must also stop the
        // app's recovery loop. DISCONNECTED there would start a fresh launch.
        let ended = |e: io::Error| Cause::stream(&e).termination();
        let reason = tokio::select! {
            biased;
            _ = &mut stop => {
                return goodbye::end(open.endpoint, open.connection, live.current().answer.attachment, (reader, writer));
            }
            result = command => result.map_or_else(ended, |_| Some(error::GRACEFUL)),
            _ = planning => Some(error::GRACEFUL),
            result = desktop::serve(live, reject.clone()), if !microphone::only(&live.current().answer.plan) && !speakers_only_plan(&live.current().answer.plan) => result.map_or_else(ended, |_| Some(error::GRACEFUL)),
            error = open.connection.closed() => Cause::connection(&error).termination(),
            result = listen => result.map_or_else(ended, Some),
            result = live.roam.monitor(live, &open.endpoint, &open.connection, &open.sockets, paused) => result,
        };
        drop(files);
        open.sockets.stop();
        let old = live.current();
        let attachment = old.answer.attachment;
        if let Some(reason) = reason {
            open.connection.close(close::DONE);
            let _ = timeout(Duration::from_millis(25), open.endpoint.wait_idle()).await;
            return Exit::Peer(reason);
        }
        // Before dispatch we still know the owner. Once RESUME may have
        // reached the host, only its validated reply can identify a target
        // for the single END worker.
        let dispatched = std::cell::Cell::new(false);
        let reconnect = async {
            let plan = old.snapshot().plan;
            let next = live.roam.recover(&dial, &old, &plan).await?;
            if next.hello.run != attachment.run {
                return Err(Failure::Stale);
            }
            // END can no longer target the old owner once RESUME is sent.
            old.connection.close(close::DONE);
            dispatched.set(true);
            let bytes = change(
                &next.connection,
                method::RESUME,
                serde_json::to_vec(&attachment),
            )
            .await?;
            let answer = validate(&bytes, next.hello.run, &plan, Some(attachment))?;
            if answer.attachment.id == attachment.id {
                return Err(Failure::Stale);
            }
            *live.active.write().unwrap() =
                Active::new(next.connection.clone(), next.sockets.clone(), answer);
            old.sockets.wake_readers();
            live.input.wake();
            Ok(next)
        };
        tokio::pin!(reconnect);
        tokio::select! {
            biased;
            _ = &mut stop => {
                if !dispatched.get() {
                    return goodbye::end(open.endpoint, open.connection, attachment, (reader, writer));
                }
                if let Ok(Ok(next)) = timeout(RETURN_ON_STOP,&mut reconnect).await {
                    return goodbye::end(next.endpoint, next.connection, live.current().answer.attachment, next.urgent);
                }
                return Exit::Peer(error::GRACEFUL);
            }
            next = &mut reconnect => match next {
                Ok(next) => open=next,
                Err(failure) => {
                    old.connection.close(close::DONE);
                    return Exit::Peer(failure.termination());
                }
            },
        }
    }
}

async fn apply(active: &Active, mut plan: Plan) -> Result<Answer, Failure> {
    let attachment = active.answer.attachment;
    let json = serde_json::to_vec(&PlanRequest {
        attachment,
        plan: plan.clone(),
    });
    let bytes = change(&active.connection, method::PLAN, json).await?;
    let answer = validate(&bytes, attachment.run, &plan, Some(attachment))?;
    if answer.attachment != attachment || answer.plan.revision <= plan.revision {
        return Err(Failure::Stale);
    }
    let kbps = answer.plan.pictures[0].bitrate_kbps;
    plan.revision = answer.plan.revision;
    plan.pictures[0].bitrate_kbps = kbps;
    if answer.tracks != active.answer.tracks || plan != answer.plan {
        return Err(Failure::Invalid);
    }
    *active.rate.lock().unwrap() = Some((plan.revision, kbps));
    Ok(answer)
}
