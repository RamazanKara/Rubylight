//! Dedicated game worker only. WASAPI captures the approved process tree,
//! never a device mix. A child render endpoint by itself says nothing about
//! sound escaping to the console, so require a separate live route check.

use super::BoundWindow;
use anyhow::{Result, ensure};
use butterpollo_session::{
    audio_scope::Identity,
    workstation::{
        game::{
            audio::{Format, Packet},
            sound::{Capture, Ended, News, Sound},
        },
        supervisor::{Refusal, RefusalReason, RefusalStep},
    },
};
use butterpollo_win_graphics::capture::{ComGuard, Priority};
#[cfg(not(target_os = "macos"))]
use butterpollo_win_io::audio::ProcessActivation;
use butterpollo_win_io::{
    audio::{Loopback, Opus},
    process::AudioProcess,
    workstation::{controllers::WorkerDevices, refusal::classify},
};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use zeroize::Zeroizing;

/// The first sound of a fresh session took Windows ten seconds. Nothing waits for this but the
/// sound itself, and giving up early would only start the same wait again.
#[cfg(windows)]
const PATIENCE: Duration = Duration::from_secs(60);

pub(super) struct Route {
    game: u32,
    /// The worker's own look at its controllers, which knows the game's private pad.
    controllers: Rc<WorkerDevices>,
    /// The worker's own look at the session's speakers, which have to stay the virtual ones.
    /// It asks Windows in full every 100 ms. In between a change that Windows reports counts.
    speakers: Box<dyn Fn() -> Result<()>>,
    lost: Cell<bool>,
}

impl Route {
    /// The provider must pin a private sink and check it continuously,
    /// including while detached. A Work worker never gets here: its host
    /// names no game in the setup it sends.
    pub(super) fn new(
        game: u32,
        controllers: Rc<WorkerDevices>,
        speakers: Box<dyn Fn() -> Result<()>>,
    ) -> Result<Self> {
        ensure!(game != 0, "no game");
        let route = Self {
            game,
            controllers,
            speakers,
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
        // Names what came or went each time, also for a route it has retired already.
        self.controllers.check()?;
        ensure!(!self.lost.replace(true), "game route retired");
        (self.speakers)().map_err(|error| {
            match classify(&error, RefusalReason::Application).step {
                Some(_) => error,
                None => error.context(RefusalStep::FeedSpeakers),
            }
        })?;
        self.controllers.check()?;
        self.lost.set(false);
        Ok(())
    }
}

pub(super) struct Playback {
    sound: Option<(Format, Sound)>,
    route: Rc<Route>,
}

impl Playback {
    pub(super) fn new(route: Rc<Route>) -> Result<Self> {
        route.check_devices(route.game.into())?;
        Ok(Self { sound: None, route })
    }

    pub(super) fn recheck(&self) -> Result<()> {
        self.route.check(self.route.game.into())
    }

    /// All that the sound's own thread has ready. An error is about the route or the window,
    /// never about a capture that is slow or broken.
    ///
    /// The worker checks the route, the approval and the window itself right before and right
    /// after every request, and sends nothing if one of them fails. Only a new capture looks once
    /// more: opening the process takes a moment.
    pub(super) fn poll(&mut self, target: &BoundWindow, format: Format) -> Result<Vec<Packet>> {
        if self.sound.is_none() {
            let process = target.audio_process()?;
            self.recheck()?;
            let sound = Sound::start(move |ended| {
                Stream::open(&process, format, ended).map_err(refused(RefusalStep::FeedSoundOpen))
            })?;
            self.sound = Some((format, sound));
        }
        let (opened, sound) = self.sound.as_ref().expect("started above");
        ensure!(*opened == format, "game audio format changed");
        Ok(sound.take_all())
    }

    pub(super) fn news(&self) -> Option<News> {
        self.sound.as_ref().and_then(|(_, sound)| sound.news())
    }
}

fn refused(step: RefusalStep) -> impl Fn(anyhow::Error) -> Refusal {
    move |error| {
        let mut refusal = classify(&error, RefusalReason::Application);
        refusal.step.get_or_insert(step);
        refusal
    }
}

/// One capture of the game's process tree. It lives and ends on the sound's thread.
struct Stream {
    process: Identity,
    capture: Loopback,
    /// When the oldest sample that is still buffered can have been captured at the earliest.
    oldest: Instant,
    encoder: Opus,
    format: Format,
    samples: Zeroizing<Vec<f32>>,
    /// How old the sound was that the capture dropped since the last packet.
    skipped: Duration,
    _priority: Priority,
    // Last, so that COM outlives the capture.
    _com: ComGuard,
}

impl Stream {
    #[cfg(target_os = "macos")]
    fn open(_: &AudioProcess, _: Format, _: &Ended) -> Result<Self> {
        anyhow::bail!("Second desktop audio capture isn't available on macOS yet.")
    }

    #[cfg(not(target_os = "macos"))]
    fn open(process: &AudioProcess, format: Format, ended: &Ended) -> Result<Self> {
        let com = ComGuard::new()?;
        let directory = crate::stream::audio_encoder::ffmpeg_directory()?;
        let layout = format
            .layout()
            .map_err(|_| anyhow::anyhow!("invalid game audio format"))?;
        let encoder = Opus::new_layout_duration(&directory, &layout, format.packet_ms())?;
        let activation = ProcessActivation::new(process.clone())?;
        let (capture, oldest) = loop {
            let started = Instant::now();
            #[cfg(windows)]
            let ready = activation.poll_within(2, 48_000, PATIENCE)?;
            #[cfg(target_os = "linux")]
            let ready = activation.poll(2)?;
            if let Some(capture) = ready {
                break (capture, started);
            }
            ensure!(!ended.yes(), "the game's sound is not wanted any more");
            ended.nap(Duration::from_millis(2));
        };
        Ok(Self {
            process: process.identity,
            capture,
            oldest,
            encoder,
            format,
            samples: Zeroizing::new(Vec::with_capacity(format.frames() * 2)),
            skipped: Duration::ZERO,
            _priority: Priority::input(),
            _com: com,
        })
    }

    fn next(&mut self) -> Result<Option<Packet>> {
        ensure!(
            self.capture.process_identity() == Some(self.process),
            "game audio source changed"
        );
        let before = Instant::now();
        let ready = self
            .capture
            .read_into(self.format.frames(), &mut self.samples)?;
        let trimmed = self.capture.take_trimmed();
        if trimmed != 0 {
            // Nobody read for a while, and the oldest sound is gone. Go on with what is left.
            let read = if ready {
                self.format.frames() as u64
            } else {
                0
            };
            let left = read + self.capture.queued_frames_48k();
            self.skipped = self
                .skipped
                .max(dropped(before, self.oldest, trimmed + left));
            self.oldest = since(before, left);
        }
        // The oldest sample may be left over from an earlier read. Never
        // refresh its timestamp just because encoding has started now.
        let captured = self.oldest;
        let packet = ready.then(|| Duration::from_millis(self.format.packet_ms().into()));
        self.oldest = remaining(before, captured, packet, self.capture.queued_frames_48k());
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

impl Capture for Stream {
    fn read(&mut self) -> Result<Option<Packet>, Refusal> {
        self.next().map_err(refused(RefusalStep::FeedSound))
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
