//! Only the control socket's small datagrams enter this worker. No picture
//! storage, decoder or queue lock is involved in playing a sound packet.
use super::*;
use crate::media::Audio;
use nightjar_engine::{audio::AudioOutput, session::audio::AudioPipeline};
use rubylight_native::wire::datagram::{CLOCK_ANSWER, HEADER_BYTES, PartHead, TAG_BYTES, kind};
use rubylight_protocol::capture_latency::CaptureClockReply;

pub(super) fn receive(
    live: Arc<Live>,
    setup: AudioSetup,
    pipe: &mut AudioPipeline,
    shared: &Shared,
    stop: &AtomicBool,
) {
    let mut packet = Vec::with_capacity(80);
    let mut stats = Default::default();
    while !stop.load(Ordering::Acquire) && !live.ended.load(Ordering::Acquire) {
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
        while !stop.load(Ordering::Acquire)
            && !live.ended.load(Ordering::Acquire)
            && Arc::ptr_eq(&active, &live.current())
        {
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
            let received = ring.recv_timeout(Duration::from_millis(wait));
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
                Ok(mut d) if now.saturating_sub(d.at) <= 50_000 => {
                    let opened = sockets
                        .receive
                        .lock()
                        .unwrap()
                        .open(&mut d.bytes[..d.size], d.at);
                    match opened {
                        Some((head, Part::Sound(sound))) => {
                            shared.received(d.size);
                            audio.push(head, sound, d.at, |bytes| play(d.at, bytes));
                        }
                        Some((head, Part::Clock(c)))
                            if head.flags & CLOCK_ANSWER != 0 && c.answered_us >= c.received_us =>
                        {
                            shared.listener.control_event(ControlEvent::CaptureClock {
                                reply: CaptureClockReply {
                                    client_us: c.asked_us,
                                    host_receive_us: c.received_us,
                                    host_send_us: c.answered_us,
                                },
                                received: Instant::now(),
                            });
                        }
                        _ => {}
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                _ => {}
            }
            audio.flush(now, |bytes| play(now, bytes));
            stats = audio.stats;
            pipe.publish_stats(stats);
            *active.audio_report.lock().unwrap() = Some(audio.state);
            let question = sockets.receive.lock().unwrap().clock.ask(now);
            if let Some(question) = question {
                packet.clear();
                packet.resize(HEADER_BYTES, 0);
                packet.extend_from_slice(
                    &PartHead {
                        kind: kind::CLOCK,
                        ..Default::default()
                    }
                    .encode(),
                );
                packet.extend_from_slice(&question.encode());
                packet.resize(packet.len() + TAG_BYTES, 0);
                let _ = sockets.send(&mut packet, Traffic::Feedback, 0);
            }
        }
    }
}
