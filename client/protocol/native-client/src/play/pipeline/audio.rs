//! Only the control socket's small datagrams enter this worker. No picture
//! storage, decoder or queue lock is involved in playing a sound packet.
use super::*;
use crate::media::Audio;
use nightjar_engine::{audio::AudioOutput, session::audio::AudioPipeline};
use rubylight_native::wire::datagram::CLOCK_ANSWER;
use rubylight_protocol::{capture_latency::CaptureClockReply, control::ClockSyncReply};

pub(super) fn receive(
    live: Arc<Live>,
    setup: AudioSetup,
    pipe: &mut AudioPipeline,
    shared: &Shared,
    stop: &AtomicBool,
) {
    let mut stats = Default::default();
    let mut feedback = Vec::with_capacity(MAX_DATAGRAM);
    let running = || {
        !stop.load(Ordering::Acquire)
            && !shared.stopping.load(Ordering::Acquire)
            && live.termination.get().is_none()
    };
    while running() {
        let active = live.current();
        let sockets = &active.sockets;
        let ring = sockets.rest.lock().unwrap();
        let sound = active.answer.tracks.sounds[0];
        let mut audio = Audio::new(
            sound.track.id,
            sound.track.epoch,
            sound.format,
            setup.samples_per_frame,
        );
        audio.stats = stats;
        let mut revision = super::super::sound_id(sound.track.epoch, sound.format);
        while running() && Arc::ptr_eq(&active, &live.current()) {
            let id = active.audio_epoch_format.load(Ordering::Acquire);
            if id != revision {
                revision = id;
                audio = Audio::new(
                    sound.track.id,
                    (id >> 8) as u16,
                    id as u8,
                    setup.samples_per_frame,
                );
                audio.stats = stats;
            }
            let wait = if audio.pending() { 10 } else { 50 };
            let wait = active.motor_deadline(&live, shared, Duration::from_millis(wait), false);
            let received = ring.recv_timeout(wait);
            let now = now_us();
            let play = |at, bytes: Option<&[u8]>| {
                pipe.play(
                    shared,
                    at,
                    bytes.map_or(AudioOutput::Lost, AudioOutput::Packet),
                )
            };
            let mut play = play;
            match received {
                // Recheck stopping, attachment and controller generations without resetting sound.
                Ok(d) if d.size == 0 => continue,
                Ok(mut d) if now.saturating_sub(d.at) <= 50_000 => {
                    let (opened, clock_sync_seq) = {
                        let mut receive = sockets.receive.lock().unwrap();
                        let opened = receive.open(&mut d.bytes[..d.size], d.at);
                        let seq = receive.take_clock_sync_seq();
                        (opened, seq)
                    };
                    match opened {
                        Some((_, Part::Feedback(report)))
                            if Arc::ptr_eq(sockets, &live.current().sockets) =>
                        {
                            live.input.ack(report.input_round, report.input_applied);
                        }
                        Some((_, Part::Haptics(h)))
                            if Arc::ptr_eq(sockets, &live.current().sockets) =>
                        {
                            active.haptics(&live, h)
                        }
                        Some((head, Part::Sound(sound))) => {
                            shared.received(d.size);
                            audio.push(head, sound, d.at, |bytes| play(d.at, bytes));
                        }
                        Some((head, Part::Clock(c)))
                            if head.flags & CLOCK_ANSWER != 0 && c.answered_us >= c.received_us =>
                        {
                            let received = Instant::now();
                            let queued = Duration::from_micros(now_us().saturating_sub(d.at));
                            let at = received.checked_sub(queued).unwrap_or(received);
                            let event = match clock_sync_seq {
                                Some(sequence) => ControlEvent::ClockSync {
                                    reply: ClockSyncReply {
                                        sequence,
                                        client_us: c.asked_us,
                                        host_receive_us: c.received_us,
                                        host_send_us: c.answered_us,
                                    },
                                    received: at,
                                },
                                None => ControlEvent::CaptureClock {
                                    reply: CaptureClockReply {
                                        client_us: c.asked_us,
                                        host_receive_us: c.received_us,
                                        host_send_us: c.answered_us,
                                    },
                                    received: at,
                                },
                            };
                            shared.listener.control_event(event);
                        }
                        _ => {}
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    // A return replaces the endpoint and with it the ring's sender.
                    if Arc::ptr_eq(&active, &live.current()) {
                        active.motor_deadline(&live, shared, Duration::ZERO, true);
                        return;
                    }
                    break;
                }
                _ => {}
            }
            audio.flush(now, |bytes| play(now, bytes));
            stats = audio.stats;
            pipe.publish_stats(stats);
            *active.audio_report.lock().unwrap() = Some(audio.state);
            if active.answer.tracks.pictures.is_empty()
                && sockets
                    .receive
                    .lock()
                    .unwrap()
                    .sound_feedback(audio.state, now, &mut feedback)
            {
                let _ = sockets.send(&mut feedback);
            }
            let _ = sockets.clock_probe(now, None);
        }
        // Only silence motors on an actual detach or end.
        if !Arc::ptr_eq(sockets, &live.current().sockets) {
            active.motor_deadline(&live, shared, Duration::ZERO, true);
        }
    }
    // Playback drops before the audio handle. Its shared stop (as well
    // as a stop between loop iterations) must leave no active motors.
    live.current()
        .motor_deadline(&live, shared, Duration::ZERO, true);
}
