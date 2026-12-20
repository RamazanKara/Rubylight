//! Sound: an output the game plays to, and the Opus stream made from it.

use crate::{capture::serialize, lock, media::Media};
use anyhow::{Context, Result, anyhow, ensure};
use butterpollo_media_policy::{audio::OpusLayout, packet::AudioPacketizer, rtsp::Negotiated};
use pipewire::{
    self as pw,
    properties::properties,
    spa::{
        param::{
            ParamType,
            audio::{AudioFormat, AudioInfoRaw, MAX_CHANNELS},
        },
        pod::{Object, Pod},
        utils::{Direction, SpaTypes},
    },
    stream::{StreamBox, StreamFlags, StreamState},
};
use std::{
    ffi::{c_int, c_void},
    ptr::NonNull,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel},
    },
    thread::JoinHandle,
    time::Duration,
};

const RATE: u32 = 48_000;
/// The output's name, which the game is told to play to.
pub(crate) const SINK: &str = "rubylight-game";

/// Speaker layouts a client can ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Speakers {
    Stereo,
    Surround51,
    Surround71,
}

impl Speakers {
    pub(crate) fn from_count(count: u32) -> Option<Self> {
        match count {
            2 => Some(Self::Stereo),
            6 => Some(Self::Surround51),
            8 => Some(Self::Surround71),
            _ => None,
        }
    }

    pub(crate) fn count(self) -> usize {
        match self {
            Self::Stereo => 2,
            Self::Surround51 => 6,
            Self::Surround71 => 8,
        }
    }

    /// `enum spa_audio_channel` values in the order clients expect.
    fn positions(self) -> [u32; MAX_CHANNELS] {
        // Front left and right, center, bass, rear left and right, side left and right.
        const ALL: [u32; 8] = [3, 4, 5, 6, 12, 13, 7, 8];
        let mut positions = [0; MAX_CHANNELS];
        for (position, speaker) in positions.iter_mut().zip(ALL.into_iter().take(self.count())) {
            *position = speaker;
        }
        positions
    }
}

/// The streams that listen.
type Tap = Arc<Mutex<Vec<SyncSender<Arc<[f32]>>>>>;

/// The output the game plays to. It lives as long as the game, so the game never notices a
/// client leaving.
pub(crate) struct Sink {
    speakers: Speakers,
    tap: Tap,
    quit: pw::channel::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Sink {
    pub(crate) fn open(speakers: Speakers) -> Result<Self> {
        let tap = Tap::default();
        let (quit, quitting) = pw::channel::channel();
        let (ready, opened) = sync_channel(1);
        let thread = std::thread::Builder::new().name("sink".to_owned()).spawn({
            let tap = tap.clone();
            move || {
                crate::priority::raise_current("sound capture");
                let result = run_sink(speakers, &tap, quitting, &ready);
                if let Err(error) = &result {
                    tracing::error!("the game's sound output failed: {error:#}");
                }
                // Nobody waits any more if it had opened.
                let _ = ready.try_send(result);
            }
        })?;
        let sink = Self {
            speakers,
            tap,
            quit,
            thread: Some(thread),
        };
        opened
            .recv_timeout(Duration::from_secs(5))
            .context("PipeWire did not open the sound output in time")??;
        Ok(sink)
    }

    /// Passes what the game plays from now on to one more stream.
    fn listen(&self) -> Receiver<Arc<[f32]>> {
        let (sender, receiver) = sync_channel(16);
        lock(&self.tap).push(sender);
        receiver
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        let _ = self.quit.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run_sink(
    speakers: Speakers,
    tap: &Tap,
    quitting: pw::channel::Receiver<()>,
    ready: &SyncSender<Result<()>>,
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
        SINK,
        properties! {
            *pw::keys::MEDIA_TYPE => "Audio",
            *pw::keys::MEDIA_CLASS => "Audio/Sink",
            *pw::keys::NODE_NAME => SINK,
            *pw::keys::NODE_DESCRIPTION => "Rubylight game sound",
            *pw::keys::NODE_LATENCY => "240/48000",
            *pw::keys::NODE_ALWAYS_PROCESS => "true",
            // Chosen only by what is told to use it.
            *pw::keys::PRIORITY_SESSION => "1",
        },
    )?;
    let failure = Arc::new(Mutex::new(None));
    let _listener = stream
        .add_local_listener_with_user_data(())
        .state_changed({
            let (main, ready, failure) = (main.clone(), ready.clone(), failure.clone());
            move |_, (), old, new| {
                tracing::info!(?old, ?new, "sound output state");
                match new {
                    StreamState::Paused | StreamState::Streaming => {
                        // Full or closed once the first of these was told.
                        let _ = ready.try_send(Ok(()));
                    }
                    StreamState::Error(error) => {
                        *lock(&failure) = Some(error);
                        main.quit();
                    }
                    StreamState::Unconnected | StreamState::Connecting => {}
                }
            }
        })
        .process({
            let tap = tap.clone();
            move |stream, ()| {
                while let Some(mut buffer) = stream.dequeue_buffer() {
                    let Some(samples) = buffer.datas_mut().first_mut().and_then(samples) else {
                        continue;
                    };
                    // One that is behind misses these; one that is gone is forgotten.
                    lock(&tap).retain(|listener| {
                        !matches!(
                            listener.try_send(samples.clone()),
                            Err(TrySendError::Disconnected(_))
                        )
                    });
                }
            }
        })
        .register()?;
    let mut info = AudioInfoRaw::new();
    info.set_format(AudioFormat::F32LE);
    info.set_rate(RATE);
    info.set_channels(speakers.count() as u32);
    info.set_position(speakers.positions());
    let bytes = serialize(Object {
        type_: SpaTypes::ObjectParamFormat.as_raw(),
        id: ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    })?;
    let mut params = [Pod::from_bytes(&bytes).context("invalid sound format")?];
    stream.connect(
        Direction::Input,
        None,
        StreamFlags::MAP_BUFFERS,
        &mut params,
    )?;
    main.run();
    match lock(&failure).take() {
        Some(error) => Err(anyhow!("{error}")),
        None => Ok(()),
    }
}

fn samples(data: &mut pw::spa::buffer::Data) -> Option<Arc<[f32]>> {
    let (offset, length) = (data.chunk().offset() as usize, data.chunk().size() as usize);
    let bytes = data.data()?.get(offset..offset.checked_add(length)?)?;
    let (samples, _) = bytes.as_chunks::<4>();
    Some(samples.iter().map(|s| f32::from_le_bytes(*s)).collect())
}

#[repr(C)]
struct OpusMsEncoder {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn opus_multistream_encoder_create(
        rate: i32,
        channels: c_int,
        streams: c_int,
        coupled: c_int,
        mapping: *const u8,
        application: c_int,
        error: *mut c_int,
    ) -> *mut OpusMsEncoder;
    fn opus_multistream_encoder_ctl(encoder: *mut OpusMsEncoder, request: c_int, ...) -> c_int;
    fn opus_multistream_encode_float(
        encoder: *mut OpusMsEncoder,
        samples: *const f32,
        frame: c_int,
        output: *mut c_void,
        room: i32,
    ) -> i32;
    fn opus_multistream_encoder_destroy(encoder: *mut OpusMsEncoder);
}

struct Opus {
    encoder: NonNull<OpusMsEncoder>,
    channels: usize,
}

impl Opus {
    fn new(layout: &OpusLayout) -> Result<Self> {
        // From `opus_defines.h`.
        const RESTRICTED_LOWDELAY: c_int = 2051;
        const SET_BITRATE: c_int = 4002;
        const SET_VBR: c_int = 4006;
        ensure!(
            layout.mapping.len() >= layout.channels,
            "incomplete sound layout"
        );
        let mut error = 0;
        // SAFETY: `mapping` has one entry per channel, as checked, and Opus checks the numbers.
        let encoder = unsafe {
            opus_multistream_encoder_create(
                RATE as i32,
                layout.channels as c_int,
                layout.streams,
                layout.coupled,
                layout.mapping.as_ptr(),
                RESTRICTED_LOWDELAY,
                &raw mut error,
            )
        };
        let encoder = NonNull::new(encoder)
            .with_context(|| format!("Opus refused the sound layout (error {error})"))?;
        let opus = Self {
            encoder,
            channels: layout.channels,
        };
        // SAFETY: Both requests take one `opus_int32`, which has `c_int`'s size here.
        let results = unsafe {
            [
                opus_multistream_encoder_ctl(encoder.as_ptr(), SET_BITRATE, layout.bitrate),
                opus_multistream_encoder_ctl(encoder.as_ptr(), SET_VBR, 0 as c_int),
            ]
        };
        ensure!(results == [0, 0], "Opus refused its settings: {results:?}");
        Ok(opus)
    }

    /// Encodes one packet's worth of interleaved samples.
    fn encode(&mut self, samples: &[f32], output: &mut [u8]) -> Result<usize> {
        let frame = samples.len() / self.channels;
        // SAFETY: `samples` holds `frame` samples for each channel, and `room` is `output`'s size.
        let length = unsafe {
            opus_multistream_encode_float(
                self.encoder.as_ptr(),
                samples.as_ptr(),
                c_int::try_from(frame)?,
                output.as_mut_ptr().cast(),
                i32::try_from(output.len())?,
            )
        };
        usize::try_from(length)
            .ok()
            .filter(|length| *length > 0)
            .with_context(|| format!("Opus failed (error {length})"))
    }
}

impl Drop for Opus {
    fn drop(&mut self) {
        // SAFETY: Came from `opus_multistream_encoder_create` and is destroyed once.
        unsafe { opus_multistream_encoder_destroy(self.encoder.as_ptr()) };
    }
}

/// Moves samples from one speaker layout to another. Speakers the app lacks are silent, and those
/// the client lacks are mixed into the others, except for the bass.
pub(crate) fn remix(samples: &[f32], from: usize, to: usize, out: &mut Vec<f32>) {
    /// How loud a speaker the client lacks is in the others, as in the usual mixes.
    const SHARE: f32 = std::f32::consts::FRAC_1_SQRT_2;
    // In the order front left and right, centre, bass, then left and right pairs.
    const FRONT: usize = 2;
    const PAIRS: usize = 4;
    for sample in samples.chunks_exact(from.max(1)) {
        let level = |speaker: usize| sample.get(speaker).copied().unwrap_or_default();
        out.extend((0..to).map(|speaker| {
            let first = if to == FRONT { PAIRS } else { to };
            // The speakers the client lacks that are on this one's side.
            let missing = (first..from)
                .filter(|other| other % 2 == speaker % 2 && (to == FRONT || speaker >= PAIRS));
            let (mut sum, mut most) = (level(speaker), 1.0);
            let centre = (to == FRONT && from > FRONT).then_some(FRONT);
            for other in missing.chain(centre) {
                sum += level(other) * SHARE;
                most += SHARE;
            }
            sum / most
        }));
    }
}

/// Streams what the game plays until `stop` is set or something fails.
pub(crate) fn run(
    sink: &Sink,
    stream: &Negotiated,
    key: [u8; 16],
    key_id: u32,
    mut media: Media,
    stop: &AtomicBool,
) -> Result<()> {
    /// Silence from the game before silence is sent in its place.
    const QUIET: Duration = Duration::from_millis(20);
    crate::priority::raise_current("audio");
    let channels = usize::from(stream.audio_channels);
    let layout = OpusLayout::select(channels, stream.audio_quality, None)?;
    let mut opus = Opus::new(&layout)?;
    let packet_ms = u32::from(stream.audio_packet_ms);
    let mut packetizer = AudioPacketizer::new(key, key_id, stream.encryption & 4 != 0, packet_ms);
    let frame = (RATE / 1000 * packet_ms) as usize * channels;
    ensure!(frame > 0, "a sound packet can't be empty");
    let packet_time = Duration::from_millis(packet_ms.into());
    let heard = sink.listen();
    let mut waiting: Vec<f32> = Vec::new();
    let mut output = vec![0; 1400];
    let mut packets = Vec::new();
    let mut quiet = false;
    while !stop.load(Ordering::Relaxed) {
        match heard.recv_timeout(if quiet { packet_time } else { QUIET }) {
            Ok(samples) => {
                quiet = false;
                remix(&samples, sink.speakers.count(), channels, &mut waiting);
            }
            Err(RecvTimeoutError::Timeout) => {
                quiet = true;
                waiting.resize(waiting.len().max(frame), 0.);
            }
            Err(RecvTimeoutError::Disconnected) => {
                anyhow::bail!("the game's sound output is gone");
            }
        }
        if !media.learn() {
            waiting.clear();
            continue;
        }
        let whole = waiting.len() / frame * frame;
        for samples in waiting[..whole].chunks_exact(frame) {
            let length = opus.encode(samples, &mut output)?;
            packetizer.encode_into(&output[..length], &mut packets)?;
            for packet in packets.drain(..) {
                media.send(&packet);
            }
        }
        waiting.drain(..whole);
    }
    Ok(())
}
