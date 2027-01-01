//! Keep application input handles usable across a native return. A handle
//! surviving teardown sees a stopped queue and cannot hold the driver open.
use super::*;
use nightjar_engine::input::event::feature;
use std::sync::Mutex;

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
                queue.poll_into(now, false, false, false, output).0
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
    Microphone(Play),
}
impl Source {
    pub fn play(&self) -> &Play {
        match self {
            Self::Picture(p) => &p.play,
            Self::Microphone(play) => play,
        }
    }
    pub fn picture(&self) -> Option<&Playback> {
        match self {
            Self::Picture(p) => Some(p),
            Self::Microphone(_) => None,
        }
    }
}

impl Native {
    /// END, then signal every producer and consumer, then join them on the
    /// same deadline. Hand both devices to the usual watched release path.
    pub(super) fn teardown(mut self, parts: &mut Parts) {
        use std::time::Instant;
        match &mut self.source {
            Source::Picture(picture) => picture.signal_stop(),
            Source::Microphone(play) => play.begin_stop(),
        }
        if let Some(audio) = &parts.audio {
            audio.signal_stop();
        }
        if let Some(input) = &self.input.driver {
            input.signal_stop();
        }

        let deadline = Instant::now() + shared::TEARDOWN_JOIN_BUDGET;
        if let Source::Picture(picture) = &mut self.source {
            parts.video_decoder = picture.join_until(deadline);
        }
        if let Some(audio) = parts.audio.take() {
            parts.audio_renderer = audio.stop_until(deadline);
        }
        if let Some(input) = &mut self.input.driver {
            input.join_until(deadline);
        }
    }
}
