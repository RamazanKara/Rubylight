//! Dedicated game worker only. WASAPI captures the approved process tree,
//! never a device mix. A child render endpoint by itself says nothing about
//! sound escaping to the console, so require a separate live route check.

use super::{BoundWindow, WorkerIdentity};
use anyhow::{Result, ensure};
use butterpollo_session::{
    audio_scope::Identity,
    workstation::{
        game::audio::{Format, Packet},
        supervisor::{RefusalReason, RefusalStep},
    },
};
use butterpollo_win_io::{
    audio::{Loopback, Opus, ProcessActivation},
    audio_route::workstation::ChildPlaybackPin,
    workstation::{controllers::WorkerDevices, refusal::classify},
};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use zeroize::Zeroizing;

pub(super) struct Route {
    game: u32,
    /// The worker's own look at its controllers, which knows the game's private pad.
    controllers: Rc<WorkerDevices>,
    endpoint: Box<dyn Fn() -> Result<()>>,
    private: Box<dyn Fn() -> bool>,
    lost: Cell<bool>,
}

impl Route {
    /// The provider must pin a private sink and check it continuously,
    /// including while detached. A Work worker never gets here: its host
    /// names no game in the setup it sends.
    pub(super) fn new(
        worker: &WorkerIdentity,
        game: u32,
        controllers: Rc<WorkerDevices>,
        private: Box<dyn Fn() -> bool>,
    ) -> Result<Self> {
        ensure!(game != 0 && private(), "private game output unavailable");
        let pin = ChildPlaybackPin::acquire(worker)?;
        Self::over(game, controllers, Box::new(move || pin.recheck()), private)
    }

    /// `endpoint` says whether the session's speakers are still the virtual ones.
    pub(super) fn over(
        game: u32,
        controllers: Rc<WorkerDevices>,
        endpoint: Box<dyn Fn() -> Result<()>>,
        private: Box<dyn Fn() -> bool>,
    ) -> Result<Self> {
        let route = Self {
            game,
            controllers,
            endpoint,
            private,
            lost: Cell::new(false),
        };
        route.check(game.into())?;
        Ok(route)
    }

    /// Only at launch and capture boundaries. The provider must separately
    /// maintain private routing throughout play and while detached.
    pub(super) fn check_devices(&self, id: u64) -> Result<()> {
        self.check(id)?;
        if self.controllers.recheck().is_err() {
            self.lost.set(true);
            anyhow::bail!("controller access could not be verified");
        }
        Ok(())
    }

    pub(super) fn check(&self, id: u64) -> Result<()> {
        ensure!(id == u64::from(self.game), "different game");
        ensure!(!self.lost.replace(true), "game route retired");
        self.controllers.check()?;
        (self.endpoint)().map_err(|error| {
            match classify(&error, RefusalReason::Application).step {
                Some(_) => error,
                None => error.context(RefusalStep::FeedSpeakers),
            }
        })?;
        ensure!((self.private)(), RefusalStep::FeedPrivacy);
        self.controllers.check()?;
        self.lost.set(false);
        Ok(())
    }
}

pub(super) struct Playback {
    stream: Option<Stream>,
    route: Rc<Route>,
}

struct Stream {
    process: Identity,
    capture: Capture,
    encoder: Opus,
    format: Format,
    samples: Zeroizing<Vec<f32>>,
    /// How old the sound was that the capture dropped since the last packet.
    skipped: Duration,
}

enum Capture {
    Opening(ProcessActivation),
    Running(Box<Loopback>, Instant),
}

impl Playback {
    pub(super) fn new(route: Rc<Route>) -> Result<Self> {
        route.check_devices(route.game.into())?;
        Ok(Self {
            stream: None,
            route,
        })
    }

    pub(super) fn recheck(&self) -> Result<()> {
        self.route.check(self.route.game.into())
    }

    pub(super) fn poll(&mut self, target: &BoundWindow, format: Format) -> Result<Option<Packet>> {
        self.recheck()?;
        target.recheck()?;
        if self.stream.is_none() {
            let process = target.audio_process()?;
            let directory = crate::stream::audio_encoder::ffmpeg_directory()?;
            let layout = format
                .layout()
                .map_err(|_| anyhow::anyhow!("invalid game audio format"))?;
            let encoder = Opus::new_layout_duration(&directory, &layout, format.packet_ms())?;
            self.recheck()?;
            target.recheck()?;
            self.stream = Some(Stream {
                process: process.identity,
                capture: Capture::Opening(ProcessActivation::new(process)?),
                encoder,
                format,
                samples: Zeroizing::new(Vec::with_capacity(format.frames() * 2)),
                skipped: Duration::ZERO,
            });
        }
        let stream = self.stream.as_mut().expect("opened game stream");
        ensure!(stream.format == format, "game audio format changed");
        let packet = stream.read()?;
        target.recheck()?;
        self.recheck()?;
        Ok(packet)
    }
}

impl Stream {
    fn read(&mut self) -> Result<Option<Packet>> {
        if let Capture::Opening(activation) = &self.capture {
            let started = Instant::now();
            let Some(capture) = activation.poll(2)? else {
                return Ok(None);
            };
            self.capture = Capture::Running(Box::new(capture), started);
        }
        let Capture::Running(capture, oldest) = &mut self.capture else {
            anyhow::bail!("game audio unavailable")
        };
        ensure!(
            capture.process_identity() == Some(self.process),
            "game audio source changed"
        );
        let before = Instant::now();
        let ready = capture.read_into(self.format.frames(), &mut self.samples)?;
        let trimmed = capture.take_trimmed();
        if trimmed != 0 {
            // Nobody read for a while, and the oldest sound is gone. Go on with what is left.
            let read = if ready {
                self.format.frames() as u64
            } else {
                0
            };
            let left = read + capture.queued_frames_48k();
            self.skipped = self.skipped.max(dropped(before, *oldest, trimmed + left));
            *oldest = since(before, left);
        }
        // The oldest sample may be left over from an earlier read. Never
        // refresh its timestamp just because encoding has started now.
        let captured = *oldest;
        let packet = ready.then(|| Duration::from_millis(self.format.packet_ms().into()));
        *oldest = remaining(before, captured, packet, capture.queued_frames_48k());
        if !ready {
            return Ok(None);
        }
        if self.samples.len() != self.format.frames() * 2
            || !self.samples.iter().all(|v| v.is_finite())
        {
            self.samples.fill(0.);
            anyhow::bail!("invalid game samples");
        }
        let encoded = self.encoder.encode(&self.samples);
        self.samples.fill(0.);
        let packet = self
            .format
            .packet(captured, encoded?)
            .map_err(|_| anyhow::anyhow!("invalid game audio"))?;
        Ok(Some(packet.after(std::mem::take(&mut self.skipped))))
    }
}

/// When the first of these 48 kHz frames was recorded, if the last one is from `now`.
fn since(now: Instant, frames: u64) -> Instant {
    now.checked_sub(Duration::from_micros(frames * 1000 / 48))
        .unwrap_or(now)
}

/// When the first of the `queued` frames was recorded, after `packet` was read from in front of them.
fn remaining(now: Instant, oldest: Instant, packet: Option<Duration>, queued: u64) -> Instant {
    match packet {
        _ if queued == 0 => now,
        None => oldest,
        // A steady WASAPI stream may keep a partial packet buffered
        // indefinitely. Advance only by the frames we consumed.
        // Windows may also deliver nothing for a while and go on without
        // catching up. What is left is then no older than its own length and
        // one period of 10 ms, or every later packet would seem late as well.
        Some(packet) => (oldest + packet).max(since(now, queued + 480)).min(now),
    }
}

/// How old the first sound of a gap was. `oldest` is from before the gap, and `frames` were
/// delivered since. After a long pause Windows itself has thrown some away as well.
fn dropped(now: Instant, oldest: Instant, frames: u64) -> Duration {
    now - since(now, frames).min(oldest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_left_after_a_gap_keeps_its_own_age() {
        let now = Instant::now() + Duration::from_secs(1);
        assert_eq!(since(now, 0), now);
        // A packet of 5 ms just read and 15 ms still waiting behind it.
        assert_eq!(since(now, 240 + 720), now - Duration::from_millis(20));
    }

    #[test]
    fn gaps_in_the_capture_never_make_the_packets_after_them_late() {
        let ms = Duration::from_millis;
        // The clock correction always leaves a few frames in the queue.
        let queued = 4;
        for packet in [5, 10, 20] {
            for (gaps, gap) in [(1, 20), (1, 42), (1, 48), (1, 100), (6, 15)] {
                let mut now = Instant::now() + Duration::from_secs(1);
                let mut oldest = since(now, queued);
                for _ in 0..gaps {
                    now += ms(gap);
                    assert_eq!(remaining(now, oldest, None, queued), oldest);
                    oldest = remaining(now, oldest, Some(ms(packet)), queued);
                    for _ in 0..3 {
                        now += ms(packet);
                        let age = now - oldest;
                        assert!(
                            age < ms(packet + 11),
                            "{gaps} x {gap}, {packet} ms: {age:?}"
                        );
                        oldest = remaining(now, oldest, Some(ms(packet)), queued);
                    }
                }
            }
        }
    }

    #[test]
    fn what_was_left_over_keeps_its_age() {
        let ms = Duration::from_millis;
        let now = Instant::now() + Duration::from_secs(1);
        let oldest = now - ms(12);
        assert_eq!(remaining(now, oldest, None, 480), oldest);
        assert_eq!(remaining(now, oldest, Some(ms(5)), 480), now - ms(7));
        assert_eq!(remaining(now, oldest, Some(ms(20)), 480), now);
        assert_eq!(remaining(now, oldest, Some(ms(5)), 0), now);
        // Sound that really waited is in the queue, and its length counts.
        let waited = now - ms(80);
        assert_eq!(remaining(now, waited, Some(ms(10)), 48 * 70), now - ms(70));
    }

    #[test]
    fn dropped_sound_is_as_old_as_the_pause_or_as_what_was_delivered() {
        let now = Instant::now() + Duration::from_secs(1);
        let ms = Duration::from_millis;
        assert_eq!(dropped(now, now - ms(2), 48 * 80), ms(80));
        assert_eq!(dropped(now, now - ms(700), 48 * 80), ms(700));
    }
}
