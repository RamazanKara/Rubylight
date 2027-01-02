//! Keep application input handles usable across a native return. A handle
//! surviving teardown sees a stopped queue and cannot hold the driver open.
use super::*;
use nightjar_engine::input::event::feature;
use std::{sync::Mutex, time::Instant};

#[derive(Clone)]
pub(super) struct Handle {
    queue: Arc<Mutex<InputQueue>>,
    wake: Option<std::thread::Thread>,
}

pub(super) struct Attached {
    pub handle: Handle,
    driver: Option<nightjar_native::play::Driver>,
}
impl Handle {
    pub fn input<R>(&self, f: impl FnOnce(&mut InputQueue) -> R) -> R {
        let mut queue = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        let result = f(&mut queue);
        if queue.needs_wake()
            && let Some(wake) = &self.wake
        {
            wake.unpark();
        }
        result
    }
}
impl Attached {
    pub fn new(play: &nightjar_native::play::Play) -> Result<Self, StartError> {
        let mut q = InputQueue::for_events(
            feature::PEN_TOUCH_EVENTS
                | feature::CONTROLLER_TOUCH_EVENTS
                | feature::TOUCHPAD_EVENTS
                | feature::TOUCHPAD_FRAME_EVENTS,
        );
        q.set_controller_identity(true);
        q.set_pen_barrel_roll(true);
        let queue = Arc::new(Mutex::new(q));
        let take = queue.clone();
        let driver = play
            .start_input(move |now, output| {
                let mut queue = take.lock().unwrap_or_else(|p| p.into_inner());
                queue
                    .poll_into(now, false, output.offline(), false, output)
                    .0
            })
            .map_err(|_| crate::connect::stream::unavailable())?;
        if driver.is_none() {
            queue.lock().unwrap().disable();
        }
        Ok(Self {
            handle: Handle {
                queue,
                wake: driver.as_ref().map(|d| d.waker()),
            },
            driver,
        })
    }
}
impl Drop for Attached {
    fn drop(&mut self) {
        self.handle
            .queue
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .disable();
    }
}

use nightjar_native::play::{Play, Playback};

pub(super) enum Source {
    Picture(Playback),
    Speakers(Play),
    Microphone(Play),
}
impl Source {
    pub fn play(&self) -> &Play {
        match self {
            Self::Picture(p) => &p.play,
            Self::Speakers(play) | Self::Microphone(play) => play,
        }
    }
    pub fn picture(&self) -> Option<&Playback> {
        match self {
            Self::Picture(p) => Some(p),
            Self::Speakers(_) | Self::Microphone(_) => None,
        }
    }
}

impl Native {
    /// END, then signal every producer and consumer, then join them on the
    /// teardown budget. Hand both devices to the usual watched release path.
    pub(super) fn teardown(mut self, parts: &mut Parts) {
        match &mut self.source {
            Source::Picture(picture) => picture.signal_stop(),
            Source::Speakers(play) => {
                play.begin_stop();
                parts.shared.stopping.store(true, Ordering::SeqCst);
                play.wake_readers();
            }
            Source::Microphone(play) => play.begin_stop(),
        }
        if let Some(audio) = &parts.audio {
            audio.signal_stop();
        }
        if let Some(input) = &self.input.driver {
            input.signal_stop();
        }

        let deadline = Instant::now() + shared::TEARDOWN_JOIN_BUDGET;
        join_workers(
            parts,
            deadline,
            |deadline| {
                if let Some(input) = &mut self.input.driver {
                    input.join_until(deadline);
                }
            },
            |deadline| match &mut self.source {
                Source::Picture(picture) => picture.join_until(deadline),
                Source::Speakers(_) | Source::Microphone(_) => None,
            },
        );
        let play = match &mut self.source {
            Source::Picture(picture) => &mut picture.play,
            Source::Speakers(play) | Source::Microphone(play) => play,
        };
        play.join_control(deadline);
    }
}

fn join_workers(
    parts: &mut Parts,
    deadline: Instant,
    input: impl FnOnce(Instant),
    picture: impl FnOnce(Instant) -> Option<Box<dyn VideoDecoder>>,
) {
    // All workers have already been signalled. Reserve the last two seconds
    // for video, just as Parts does, even if a sound service never answers.
    let audio_deadline = deadline - Duration::from_secs(2);
    input(Instant::now() + Duration::from_millis(500));
    if let Some(audio) = parts.audio.take()
        && let Some(renderer) = audio.stop_until(audio_deadline)
    {
        shared::release_audio(renderer, audio_deadline, &parts.shared);
    }
    parts.video_decoder = picture(deadline);
}

#[test]
fn a_stuck_picture_cannot_hold_sound_and_input_until_the_deadline() {
    use std::sync::mpsc;
    struct Output(mpsc::Sender<()>);
    impl Listener for Output {}
    impl AudioRenderer for Output {
        fn init(&mut self, _: &AudioSetup) -> Result<(), i32> {
            Ok(())
        }
        fn play(&mut self, _: Option<&[u8]>) {}
        fn cleanup(&mut self) {
            self.0.send(()).unwrap();
        }
    }

    let (release, released) = mpsc::channel();
    let mut parts = Parts::new(Arc::new(Output(release.clone())), false, false);
    parts.audio = Some(
        audio::AudioStream::start(
            || {
                Ok(
                    |_: &mut audio::AudioPipeline,
                     _: &Arc<Shared>,
                     _: &std::sync::atomic::AtomicBool| {},
                )
            },
            Box::new(Output(release)),
            true,
            parts.audio_shared.clone(),
            parts.shared.clone(),
        )
        .unwrap(),
    );
    parts.audio.as_ref().unwrap().signal_stop();
    let (joined, input) = mpsc::channel();
    join_workers(
        &mut parts,
        Instant::now() + shared::TEARDOWN_JOIN_BUDGET,
        |deadline| {
            assert!(deadline > Instant::now());
            joined.send(()).unwrap();
        },
        |deadline| {
            // Model a decoder that cannot return until the other workers finish.
            let result = input.recv_timeout(Duration::from_millis(100));
            assert!(result.is_ok(), "input still waiting behind video");
            assert!(
                released.try_recv().is_ok(),
                "audio still waiting behind video"
            );
            assert!(deadline > Instant::now());
            None
        },
    );
    assert!(parts.teardown());
}
