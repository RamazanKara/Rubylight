//! Native frame source for Nightjar's existing decoder and renderer pipelines.
mod audio;
mod frame;

use super::{Active, Live, Play, setup};
use crate::media::{Picture, Video};
use nightjar_engine::{
    control::ControlEvent,
    session::{
        AudioRenderer, AudioSetup, SessionConfig, Shared, Stage, StartError, VideoDecoder,
        audio::{AudioShared, AudioStream},
        error,
        net::{BatchReceiver, ReceiveBuffer},
        now_us,
        shared::{CleanupGuard, TEARDOWN_JOIN_BUDGET, ends_by},
        video::{self, DecoderFeedback, Direct, KeyFrameRequests, Sink, VideoPipeline, lock},
    },
    stream_settings::{CAPABILITY_DIRECT_SUBMIT, NegotiatedStream, VIDEO_FORMAT_MASK_PYROWAVE},
    video::{Frame, FrameBuffer, FrameType, VideoSink, VideoStats},
};
use rubylight_native::wire::datagram::{MAX_DATAGRAM, Part};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub struct Source {
    video: Video,
    origin: Option<u64>,
    key_us: u64,
    buffers: Vec<Vec<FrameBuffer>>,
}

impl DecoderFeedback for Source {
    const TRACK_DECODED: bool = true;
    fn stats(&self) -> VideoStats {
        self.video.stats
    }
    fn frame_decoded(&mut self, _kind: FrameType) {}
    fn request_decoder_refresh(&mut self, sink: &mut impl VideoSink) {
        sink.flush_frames();
        self.video.refresh();
    }
    fn recover_with_idr_only(&mut self) {
        self.video.idr_only();
    }
    fn recycle(&mut self, mut frame: Frame) {
        self.video.recycle_data(frame.data);
        if self.buffers.len() < 4 {
            frame.buffers.clear();
            self.buffers.push(frame.buffers);
        }
    }
}

type Worker = JoinHandle<Option<Box<dyn VideoDecoder>>>;

pub struct Playback {
    pub play: Play,
    pub video: Arc<VideoPipeline<Source>>,
    pub receive_buffer: Option<ReceiveBuffer>,
    session: Arc<Shared>,
    receive: Option<Worker>,
    decoder: Option<Worker>,
}

pub struct Started {
    pub playback: Playback,
    pub audio: AudioStream,
    pub outcome: NegotiatedStream,
}

fn failed(stage: Stage, code: i32) -> StartError {
    StartError {
        stage,
        code,
        message: "The native stream could not start.".into(),
        video_abandoned: false,
    }
}

impl Play {
    pub fn start_media(
        self,
        config: SessionConfig,
        mut decoder: Box<dyn VideoDecoder>,
        mut renderer: Box<dyn AudioRenderer>,
        session: Arc<Shared>,
        audio_shared: Arc<AudioShared>,
    ) -> Result<Started, StartError> {
        self.roaming(config.roaming);
        let active = self.live.current();
        let _ = self.live.shared.set(Arc::downgrade(&session));
        let listener = &session.listener;
        let (mut outcome, video_setup, sound) =
            setup::setup(&active.answer.plan, config.stream.clone())
                .ok_or_else(|| failed(Stage::VideoStreamInit, error::UNUSABLE_ANSWER))?;
        outcome
            .host_control_messages
            .push(rubylight_protocol::cursor_shape::CURSOR_SHAPE_REQUEST_MESSAGE_TYPE);
        outcome
            .host_control_messages
            .push(rubylight_protocol::cursor_shape::CURSOR_POSITION_MESSAGE_TYPE);
        outcome
            .host_control_messages
            .push(rubylight_protocol::control::CLOCK_SYNC_MESSAGE_TYPE);
        if self.live.clipboard {
            outcome
                .host_control_messages
                .push(rubylight_protocol::clipboard_sync::CLIPBOARD_SYNC_MESSAGE_TYPE);
        }
        outcome.host_roaming = true;
        outcome.host_pen_touch = true;
        outcome.host_pen_barrel_roll = true;
        if self.live.rate_change {
            outcome
                .host_control_messages
                .push(rubylight_protocol::rate_change::RATE_CHANGE_MESSAGE_TYPE);
        }
        if self.live.extensions.access_notice {
            outcome
                .host_control_messages
                .push(rubylight_protocol::access::ACCESS_UPDATE_MESSAGE_TYPE);
        }
        if self.live.extensions.launch_curtain {
            outcome
                .host_control_messages
                .push(rubylight_protocol::launch_curtain::LAUNCH_CURTAIN_STATE_MESSAGE_TYPE);
        }
        if self.live.extensions.running_game {
            outcome
                .host_control_messages
                .push(rubylight_protocol::running_game::RUNNING_GAME_MESSAGE_TYPE);
        }
        if self.live.extensions.guests_changed {
            outcome
                .host_control_messages
                .push(rubylight_protocol::guests_changed::GUESTS_CHANGED_MESSAGE_TYPE);
        }
        let track = active.answer.tracks.pictures[0].track;
        let mut video_state = Video::new(track.id, track.epoch);
        if active
            .answer
            .plan
            .pictures
            .first()
            .is_none_or(|p| !p.invalidation)
        {
            video_state.idr_only();
        }
        let source = Source {
            video: video_state,
            origin: None,
            key_us: 0,
            buffers: Vec::with_capacity(4),
        };
        let video = Arc::new(
            VideoPipeline::with_queue_bound(source, config.decode_queue_bound)
                .with_launch(config.timeline.clone(), session.clone()),
        );
        let mut playback = Playback {
            play: self,
            video: video.clone(),
            session: session.clone(),
            receive: None,
            decoder: None,
            receive_buffer: active.sockets.buffer,
        };
        let vs = Stage::VideoStreamStart;
        let sound_stage = Stage::AudioStreamStart;
        listener.host_control_messages(&outcome.host_control_messages);
        listener.capture_timing(true);
        listener.announced_hdr_format(outcome.config.hdr_format);
        listener.stage_starting(vs);
        decoder
            .setup(&video_setup)
            .map_err(|code| failed(vs, code))?;
        decoder.start();
        let mut guard = CleanupGuard::new(decoder);
        let direct = config.stream.video_capabilities & CAPABILITY_DIRECT_SUBMIT != 0
            && video_setup.format & VIDEO_FORMAT_MASK_PYROWAVE == 0;
        let refresh =
            KeyFrameRequests::with_min_window(video_setup.fps, config.idr_request_interval);
        if !direct {
            playback.decoder = Some(
                video::start_decoder(guard, video.clone(), session.clone(), refresh, Vec::clear)
                    .map_err(|_| failed(vs, error::FAILED))?,
            );
            guard = CleanupGuard::empty();
        }
        let live = playback.play.live.clone();
        let shared = session.clone();
        playback.receive = Some(
            thread::Builder::new()
                .name("VideoRecv".into())
                .spawn(move || {
                    shared.prioritize_receive_thread(direct);
                    let mut direct = guard.take().map(|d| {
                        Direct::new(
                            d,
                            KeyFrameRequests::with_min_window(
                                video_setup.fps,
                                config.idr_request_interval,
                            ),
                        )
                    });
                    if receive(&live, &config, &shared, &video, &mut direct).is_err()
                        && !shared.stopping.load(Ordering::Acquire)
                    {
                        shared.terminate(error::DISCONNECTED);
                    }
                    direct.map(|d| d.decoder)
                })
                .map_err(|_| failed(vs, error::FAILED))?,
        );
        listener.stage_complete(vs);
        listener.stage_starting(sound_stage);
        renderer
            .init(&sound)
            .map_err(|code| failed(sound_stage, code))?;
        renderer.start();
        let hires = sound
            .pcm_format
            .map(|f| (f.rate_hz, sound.samples_per_frame));
        let duration = hires.map_or(sound.packet_duration_ms * 1000, |(rate, frames)| {
            (u64::from(frames) * 1_000_000 / u64::from(rate)) as u32
        });
        audio_shared.set_timing(sound.packet_duration_ms, duration, hires);
        let live = playback.play.live.clone();
        let audio = AudioStream::start(
            || {
                Ok(
                    move |pipe: &mut _, shared: &Arc<Shared>, stop: &AtomicBool| {
                        audio::receive(live, sound, pipe, shared, stop)
                    },
                )
            },
            renderer,
            outcome.config.audio_capabilities & CAPABILITY_DIRECT_SUBMIT != 0,
            audio_shared,
            session.clone(),
        )
        .map_err(|_| failed(sound_stage, error::FAILED))?;
        listener.stage_complete(sound_stage);
        listener.connection_started();
        Ok(Started {
            playback,
            audio,
            outcome,
        })
    }

    pub fn start_speakers(
        self,
        config: SessionConfig,
        mut renderer: Box<dyn AudioRenderer>,
        session: Arc<Shared>,
        audio_shared: Arc<AudioShared>,
    ) -> Result<(Self, AudioStream, NegotiatedStream), StartError> {
        self.roaming(config.roaming);
        let active = self.live.current();
        let _ = self.live.shared.set(Arc::downgrade(&session));
        let listener = &session.listener;
        let sound_stage = Stage::AudioStreamStart;
        let (outcome, sound) = setup::setup_speakers(&active.answer.plan, config.stream.clone())
            .ok_or_else(|| failed(sound_stage, error::UNUSABLE_ANSWER))?;
        listener.capture_timing(true);
        listener.stage_starting(sound_stage);
        renderer
            .init(&sound)
            .map_err(|code| failed(sound_stage, code))?;
        renderer.start();
        let hires = sound
            .pcm_format
            .map(|f| (f.rate_hz, sound.samples_per_frame));
        let duration = hires.map_or(sound.packet_duration_ms * 1000, |(rate, frames)| {
            (u64::from(frames) * 1_000_000 / u64::from(rate)) as u32
        });
        audio_shared.set_timing(sound.packet_duration_ms, duration, hires);
        let live = self.live.clone();
        let audio = AudioStream::start(
            || {
                Ok(
                    move |pipe: &mut _, shared: &Arc<Shared>, stop: &AtomicBool| {
                        audio::receive(live, sound, pipe, shared, stop)
                    },
                )
            },
            renderer,
            outcome.config.audio_capabilities & CAPABILITY_DIRECT_SUBMIT != 0,
            audio_shared,
            session.clone(),
        )
        .map_err(|_| failed(sound_stage, error::FAILED))?;
        listener.stage_complete(sound_stage);
        listener.connection_started();
        Ok((self, audio, outcome))
    }
}

impl Playback {
    pub fn request_idr(&self) {
        lock(&self.video.receiver).video.refresh();
    }

    /// Wake both socket readers and queued decode before the first join.
    pub fn signal_stop(&mut self) {
        self.play.begin_stop();
        self.session.stopping.store(true, Ordering::SeqCst);
        self.play.live.current().sockets.wake_readers();
        self.video.queue.shutdown();
    }

    /// The facade hands the decoder back to Parts for its watched cleanup.
    pub fn join_until(&mut self, deadline: Instant) -> Option<Box<dyn VideoDecoder>> {
        let mut returned = None;
        for worker in [self.receive.take(), self.decoder.take()]
            .into_iter()
            .flatten()
        {
            if !ends_by(&worker, deadline) {
                // A late driver can still be borrowing the GPU. Keep the
                // restart interlock even if it eventually returns the decoder.
                self.session.video_abandoned.store(true, Ordering::Release);
                watch_video(worker, self.session.clone());
                continue;
            }
            match worker.join() {
                Ok(Some(decoder)) => returned = Some(decoder),
                Ok(None) => {}
                Err(_) => {
                    self.session.video_abandoned.store(true, Ordering::Release);
                    self.session
                        .warn("The native video worker panicked during shutdown.");
                }
            }
        }
        returned
    }
}

// Only a missed deadline needs a waiter. Never call into the decoder
// concurrently with a blocked submit, even when the owner has gone away.
fn watch_video(worker: Worker, session: Arc<Shared>) {
    session.warn("Waiting for the native video worker after the teardown deadline.");
    let warn = session.clone();
    if let Err(e) = thread::Builder::new()
        .name("VideoRelease".into())
        .spawn(move || {
            let watch =
                nightjar_engine::hang::HangWatch::start("the native video worker", move |line| {
                    warn.warn(line)
                });
            if let Ok(Some(mut decoder)) = worker.join() {
                watch.next("closing the video decoder");
                decoder.stop();
                decoder.cleanup();
            }
        })
    {
        session.warn(&format!(
            "Could not watch the late native video worker: {e}"
        ));
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        if self.receive.is_none() && self.decoder.is_none() {
            return;
        }
        // Partial startup and standalone Play owners have no facade Parts.
        self.signal_stop();
        let deadline = Instant::now() + TEARDOWN_JOIN_BUDGET;
        let decoder = self.join_until(deadline);
        self.play.join_control(deadline);
        if let Some(mut decoder) = decoder {
            let session = self.session.clone();
            let _watch =
                nightjar_engine::hang::HangWatch::start("closing the video decoder", move |line| {
                    session.warn(line)
                });
            decoder.stop();
            decoder.cleanup();
            drop(decoder);
        }
    }
}

fn receive(
    live: &Live,
    config: &SessionConfig,
    shared: &Shared,
    video: &VideoPipeline<Source>,
    direct: &mut Option<Direct>,
) -> io::Result<()> {
    let mut previous = None;
    let mut signals = Vec::with_capacity(8);
    let mut packet = Vec::with_capacity(MAX_DATAGRAM);
    let mut previous_socket = Arc::downgrade(&live.current().sockets);
    let started = Instant::now();
    let wait = if config.first_video_wait.is_zero() {
        Duration::from_secs(10)
    } else {
        config.first_video_wait
    };
    while !shared.stopping.load(Ordering::Acquire) && live.termination.get().is_none() {
        let active = live.current();
        let sockets = &active.sockets;
        let track = active.answer.tracks.pictures[0].track;
        if !previous_socket.ptr_eq(&Arc::downgrade(sockets)) {
            video
                .queue
                .flush_staged_into(None, |frame| video.returns.give(frame));
            let mut source = lock(&video.receiver);
            let stats = source.video.stats;
            source.video = Video::new(track.id, track.epoch);
            if active
                .answer
                .plan
                .pictures
                .first()
                .is_none_or(|p| !p.invalidation)
            {
                source.video.idr_only();
            }
            source.video.stats = stats;
            video.counters.decoded_picture.store(0, Ordering::Release);
        }
        previous_socket = Arc::downgrade(sockets);
        let mut pictures = sockets
            .pictures
            .lock()
            .unwrap()
            .take()
            .ok_or(std::io::ErrorKind::InvalidData)?;
        let mut batch = BatchReceiver::new(&pictures, MAX_DATAGRAM, config.receive_coalescing);
        while !shared.stopping.load(Ordering::Acquire)
            && live.termination.get().is_none()
            && Arc::ptr_eq(&active, &live.current())
        {
            let count =
                match sockets
                    .picture_wake
                    .receive(&mut batch, &pictures, Duration::from_millis(50))
                {
                    Ok(n) => n,
                    Err(_) => {
                        // The old interface can disappear ahead of the OS callback.
                        // The control task owns the reconnect decision.
                        if let Some(next) = sockets
                            .picture_wake
                            .wait(Duration::from_millis(50), &shared.stopping)
                        {
                            pictures = next;
                            batch = BatchReceiver::new(
                                &pictures,
                                MAX_DATAGRAM,
                                config.receive_coalescing,
                            );
                        }
                        continue;
                    }
                };
            if count == 0
                && let Some(next) = sockets.picture_wake.take()
            {
                pictures = next;
                batch = BatchReceiver::new(&pictures, MAX_DATAGRAM, config.receive_coalescing);
                continue;
            }
            if count == 0
                && (shared.stopping.load(Ordering::Acquire)
                    || live.termination.get().is_some()
                    || !Arc::ptr_eq(&active, &live.current()))
            {
                break;
            }
            let now = now_us();
            let mut source = lock(&video.receiver);
            video.returns.take_into(&mut *source);
            let epoch = active.video_epoch.load(Ordering::Acquire);
            source.video.change(epoch);
            if video.counters.decoded_key_us.load(Ordering::Acquire) == source.key_us {
                source
                    .video
                    .decoded(video.counters.decoded_picture.load(Ordering::Acquire));
            }
            for i in 0..count {
                let at = batch.arrival_us(i).unwrap_or(now);
                let bytes = batch.datagram_mut(i);
                let size = bytes.len();
                if sockets.files.forward(bytes) {
                    continue;
                }
                let opened = sockets.receive.lock().unwrap().open(bytes, at);
                match opened {
                    Some((head, Part::Shard(shard, data))) => {
                        shared.received(size);
                        let Some(picture) = source.video.push(head, shard, data, at) else {
                            continue;
                        };
                        let Some(frame) = source.frame(picture, &active, config, shared, now)
                        else {
                            continue;
                        };
                        let mut sink = Sink {
                            shared: video,
                            direct: direct.as_mut(),
                            staged: None,
                            signals: &mut signals,
                            recovery_anchor: None,
                            frame_completed: false,
                        };
                        sink.incoming_frame(frame.number, frame.rtp_timestamp);
                        if let Err(frame) = sink.frame(frame) {
                            source.recycle(frame);
                            source.video.stats.decoder_drops += 1;
                            source.request_decoder_refresh(&mut sink);
                        }
                    }
                    Some((head, Part::Beside(piece))) => source.video.beside(head, piece),
                    _ => {}
                }
            }
            video.publish_stats(source.stats(), &mut previous);
            let audio = *active.audio_report.lock().unwrap();
            let send = sockets.receive.lock().unwrap().feedback(
                &mut source.video,
                audio,
                now,
                &mut packet,
            );
            drop(source);
            if send {
                let _ = sockets.send(&mut packet);
            }
            if let Some(decoder) = direct {
                decoder.submit(video, &mut signals);
                decoder.settle(&mut *lock(&video.receiver), video, &mut signals);
                decoder.send_held(video, &mut signals);
                signals.clear();
            }
            if !video.key_frame.load(Ordering::Relaxed) && started.elapsed() > wait {
                shared.terminate(if video.stats().packets_received == 0 {
                    error::NO_VIDEO_TRAFFIC
                } else {
                    error::NO_VIDEO_FRAME
                });
                return Ok(());
            }
        }
    }
    if let Some(&reason) = live.termination.get() {
        shared.terminate(reason);
    }
    Ok(())
}
