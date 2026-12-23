//! Per-window capture scheduling. A deadline only permits an attempt. The
//! worker and live publisher must still pass every capture and delivery check.

use super::{
    Coordinator, CoordinatorError, CoordinatorLock, Feed, ProviderError, Surface, WindowSource,
    WorkstationProvider, stale, unavailable,
};
use butterpollo_media_policy::workstation::{
    Activity, CaptureAction, Decision, MAX_BITRATE_KBPS, MAX_FPS, MAX_SAMPLE_GAP, NegotiatedCaps,
    Profile, Sample, UserChoices, WorkstationGovernor, cadence::Cadence,
};
use std::time::{Duration, Instant};

/// Immutable projection from the already negotiated encoder. No client
/// command may raise either limit or change the negotiated pixel format.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct StreamFormat {
    rate_millihz: u32,
    bitrate_kbps: u32,
    full_chroma: bool,
    pub(super) window: Option<super::video::WindowFormat>,
}

impl StreamFormat {
    pub fn new(
        rate_millihz: u32,
        bitrate_kbps: u32,
        full_chroma: bool,
    ) -> Result<Self, ProviderError> {
        if !(1000..=MAX_FPS * 1000).contains(&rate_millihz)
            || !(1..=MAX_BITRATE_KBPS).contains(&bitrate_kbps)
        {
            return Err(ProviderError::Unavailable);
        }
        Ok(Self {
            rate_millihz,
            bitrate_kbps,
            full_chroma,
            window: None,
        })
    }

    pub fn rate_millihz(self) -> u32 {
        self.rate_millihz
    }
    pub fn bitrate_kbps(self) -> u32 {
        self.bitrate_kbps
    }
    pub fn full_chroma(self) -> bool {
        self.full_chroma
    }

    fn caps(self) -> NegotiatedCaps {
        NegotiatedCaps {
            min_fps: 1,
            max_fps: self.rate_millihz.div_ceil(1000),
            min_bitrate_kbps: 1,
            max_bitrate_kbps: self.bitrate_kbps,
            full_chroma: self.full_chroma,
        }
    }

    fn interval(self) -> Duration {
        Duration::from_nanos(1_000_000_000_000u64.div_ceil(u64::from(self.rate_millihz)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TickState {
    /// No worker traffic was needed yet.
    Waiting,
    /// The worker had no fresh image. Never recycle a previous picture.
    Idle,
    /// Only poll the pending submission until it finishes.
    Encoding,
    /// Deliver this picture to each authorized receiver before advancing.
    Picture,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tick {
    pub state: TickState,
    pub next_due: Instant,
    pub decision: Decision,
    /// Elapsed submission through completion including worker IPC. This is
    /// per-window service time, not the physical game's frame time or GPU use.
    pub service_time: Option<Duration>,
}

/// How long after an empty look a moving window is looked at again.
const LOOK_AGAIN: Duration = Duration::from_millis(2);

/// A moving window's picture that wasn't there yet when its turn began.
struct Missed {
    /// The rhythm from before the turn. The late picture still belongs to it.
    before: Cadence,
    look: Duration,
    until: Duration,
}

pub(super) struct Pacing {
    pub(super) format: StreamFormat,
    governor: WorkstationGovernor,
    cadence: Cadence,
    before: Cadence,
    origin: Instant,
    last_tick: Instant,
    last_attempt: Option<Duration>,
    /// The last turn found a new picture, so the next one probably comes in time too.
    moving: bool,
    missed: Option<Missed>,
    activity: Activity,
    discontinuous: bool,
    service: Option<Duration>,
    poll_due: Option<Instant>,
    decision: Decision,
}

impl Pacing {
    fn new(format: StreamFormat, origin: Instant) -> Self {
        let governor =
            WorkstationGovernor::new(format.caps(), Profile::default(), UserChoices::default());
        let decision = governor.current_decision();
        Self {
            format,
            governor,
            decision,
            origin,
            last_tick: origin,
            last_attempt: None,
            moving: false,
            missed: None,
            cadence: Cadence::default(),
            before: Cadence::default(),
            activity: Activity::NONE,
            discontinuous: false,
            service: None,
            poll_due: None,
        }
    }

    /// What this window may reach at the moment, by its limits and its load.
    pub(super) fn target_fps(&self) -> u32 {
        self.decision.target_fps
    }

    pub(super) fn completed(&mut self, time: Duration) {
        self.service = Some(time);
    }

    pub(super) fn input(&mut self) {
        self.activity.input = true;
    }

    pub(super) fn refresh(&mut self) {
        self.activity.content_changed = true;
    }

    fn record(&mut self, now: Instant, sample: Sample) -> Result<(), CoordinatorError> {
        if now < self.last_tick {
            return Err(unavailable());
        }
        // Keep short-lived wakeups across polls and early timer callbacks.
        self.activity.input |= sample.activity.input;
        self.activity.content_changed |= sample.activity.content_changed;
        self.activity.video |= sample.activity.video;
        self.discontinuous |= sample.discontinuous || now - self.last_tick > MAX_SAMPLE_GAP;
        if self.discontinuous {
            self.service = None;
        }
        self.last_tick = now;
        Ok(())
    }

    fn due(&self, pending: bool) -> Result<Instant, CoordinatorError> {
        if pending {
            return self.poll_due.ok_or_else(unavailable);
        }
        if let Some(missed) = &self.missed {
            return self.origin.checked_add(missed.look).ok_or_else(unavailable);
        }
        let now = self.last_tick - self.origin;
        let mut deadline = self
            .cadence
            .next_due(
                now,
                self.decision,
                self.activity.any() || self.discontinuous,
            )
            .map_err(|_| unavailable())?;
        // The governor works in whole FPS. Preserve a negotiated fractional
        // ceiling such as 59.94 even when the nominal target is 60.
        if !self.format.rate_millihz.is_multiple_of(1000)
            && let Some(last) = self.last_attempt
        {
            deadline = deadline.max(last.saturating_add(self.format.interval()));
        }
        self.origin.checked_add(deadline).ok_or_else(unavailable)
    }

    fn begin(&mut self, mut sample: Sample) -> Result<bool, CoordinatorError> {
        if self.last_tick < self.due(false)? {
            return Ok(false);
        }
        let elapsed = self.last_tick - self.origin;
        if self
            .missed
            .take_if(|missed| elapsed >= missed.until)
            .is_some()
        {
            // The loop came back too late for another look. This is a turn of its own.
            self.moving = false;
        }
        // This turn has its sample already.
        let again = self.missed.is_some();
        self.before = self.cadence.clone();
        if !self
            .cadence
            .started(
                elapsed,
                self.decision,
                self.activity.any() || self.discontinuous,
            )
            .map_err(|_| unavailable())?
        {
            return Ok(false);
        }
        if again {
            return Ok(true);
        }
        // The cadence counts in whole FPS, so it can't say when a fractional turn began.
        let turn = self
            .last_attempt
            .map(|last| last.saturating_add(self.format.interval()))
            .filter(|turn| *turn <= elapsed);
        self.last_attempt = self.cadence.last().max(turn);
        sample.activity = std::mem::take(&mut self.activity);
        sample.discontinuous = std::mem::take(&mut self.discontinuous);
        // Consume a completed measurement at most once. A missing sample
        // cannot count as sustained encoder or network pressure.
        if let Some(duration) = self.service.take()
            && sample.frame_time_us.is_none()
            && sample.frame_budget_us.is_none()
        {
            sample.frame_time_us = Some(u32::try_from(duration.as_micros()).unwrap_or(u32::MAX));
            sample.frame_budget_us = Some(1_000_000u32.div_ceil(self.decision.target_fps));
        }
        self.decision = self
            .governor
            .observe(elapsed, sample)
            .map_err(|_| unavailable())?;
        // The deadline was computed from the preceding decision. A new
        // throttle or idle decision governs the *next* interval. Do not
        // discard the wakeup or sample by waiting a second interval here.
        Ok(true)
    }

    /// The look that `begin` allowed is over. A window and this loop both run at some
    /// 60 Hz, but not in step: without another look a picture that comes a moment late
    /// waits for a whole turn, and the one after it is skipped.
    fn looked(&mut self, found: bool) -> Result<(), CoordinatorError> {
        let now = self.last_tick - self.origin;
        let missed = self.missed.take();
        if found {
            self.moving = true;
            // A fresh capture interrupts any period of unchanged content.
            // Preserve a load decision unless we actually woke from idle.
            let activity = Activity {
                content_changed: true,
                ..Activity::NONE
            };
            let wake = self
                .governor
                .wake(now, activity)
                .map_err(|_| unavailable())?;
            if self.decision.action == CaptureAction::SkipDuplicate {
                self.decision = wake;
            }
            return Ok(());
        }
        if !self.moving || self.decision.action != CaptureAction::Encode {
            self.moving = false;
            return Ok(());
        }
        let until = missed
            .as_ref()
            .map_or(now + self.decision.active_period(), |missed| missed.until);
        if now + LOOK_AGAIN >= until {
            // It stopped moving. The turn is over like any other.
            self.moving = false;
            return Ok(());
        }
        let before = missed.map_or_else(|| self.before.clone(), |missed| missed.before);
        self.cadence = before.clone();
        self.missed = Some(Missed {
            before,
            look: now + LOOK_AGAIN,
            until,
        });
        Ok(())
    }
}

/// When to poll an unfinished encode again, given the time its last poll was due and returned.
pub(super) fn retry_due(now: Instant, done: Instant) -> Option<Instant> {
    const INTERVAL: Duration = Duration::from_millis(1);
    let due = now.checked_add(INTERVAL)?;
    if due > done {
        Some(due)
    } else {
        done.checked_add(INTERVAL)
    }
}

impl<S: WindowSource> Feed<S> {
    pub fn paced(surface: Surface, source: S, format: StreamFormat) -> Self {
        let mut feed = Self::new(surface, source);
        feed.pacing = Some(Pacing::new(format, Instant::now()));
        feed
    }

    pub(in crate::workstation) fn apply_profile(&mut self, profile: Profile) {
        if let Some(pacing) = &mut self.pacing {
            pacing.governor.set_profile(profile);
            pacing.decision = pacing.governor.current_decision();
        }
    }

    /// Apply only this stream's explicit choices, preserving negotiated caps.
    pub fn set_choices(&mut self, choices: UserChoices) -> Result<(), CoordinatorError> {
        let pacing = self.pacing.as_mut().ok_or_else(stale)?;
        pacing.governor.set_choices(choices);
        pacing.decision = pacing.governor.current_decision();
        Ok(())
    }

    pub fn next_tick(&self) -> Result<Instant, CoordinatorError> {
        self.pacing
            .as_ref()
            .ok_or_else(stale)?
            .due(self.pending.is_some())
    }

    /// The caller supplies its local monotonic event-loop time. Never use a
    /// media timestamp or a peer's clock for scheduling. Only an authorized
    /// source can produce a frame. No worker or scheduler thread sleeps here.
    pub fn tick<P: WorkstationProvider>(
        &mut self,
        mut host: &mut Coordinator<P>,
        now: Instant,
        sample: Sample,
    ) -> Result<Tick, CoordinatorError> {
        self.run_tick_unlocked(&mut host, now, sample, MAX_BITRATE_KBPS)
    }

    pub(super) fn advance_paced_unlocked<P: WorkstationProvider, L: CoordinatorLock<P>>(
        &mut self,
        lock: &mut L,
        bitrate: u32,
    ) -> Result<bool, CoordinatorError> {
        self.run_tick_unlocked(lock, Instant::now(), Sample::default(), bitrate)
            .map(|tick| tick.state == TickState::Picture)
    }

    fn run_tick_unlocked<P: WorkstationProvider, L: CoordinatorLock<P>>(
        &mut self,
        lock: &mut L,
        now: Instant,
        sample: Sample,
        limit: u32,
    ) -> Result<Tick, CoordinatorError> {
        let result = self.scheduled_step_unlocked(lock, now, sample, limit);
        if result.is_err() {
            self.retire_locked(lock);
        }
        result
    }

    fn scheduled_step_unlocked<P: WorkstationProvider, L: CoordinatorLock<P>>(
        &mut self,
        lock: &mut L,
        now: Instant,
        sample: Sample,
        limit: u32,
    ) -> Result<Tick, CoordinatorError> {
        let (polling, budget) = {
            let mut host = lock.lock().map_err(CoordinatorError::Provider)?;
            if limit == 0 {
                return Err(stale());
            }
            self.validate_live(&mut host)?;
            let pacing = self.pacing.as_mut().ok_or_else(stale)?;
            pacing.record(now, sample)?;
            let polling = self.pending.is_some();
            let waiting = if polling {
                now < pacing.due(true)?
            } else {
                !pacing.begin(sample)?
            };
            if waiting {
                return Ok(Tick {
                    state: TickState::Waiting,
                    next_due: pacing.due(polling)?,
                    decision: pacing.decision,
                    service_time: None,
                });
            }
            (polling, pacing.decision.target_bitrate_kbps.min(limit))
        };
        let ready = self.drive_unlocked(lock, budget)?;
        let pacing = self.pacing.as_mut().ok_or_else(stale)?;
        pacing.poll_due = None;
        let (state, service_time) = if ready {
            (TickState::Picture, pacing.service)
        } else if self.pending.is_some() {
            // Polls keep their one millisecond rhythm. Only a poll that outlasted
            // it moves the next deadline, which would otherwise already be past.
            let done = if polling { Instant::now() } else { now };
            pacing.poll_due = Some(retry_due(now, done).ok_or_else(unavailable)?);
            (TickState::Encoding, None)
        } else {
            (TickState::Idle, None)
        };
        if !polling {
            pacing.looked(state != TickState::Idle)?;
        }
        Ok(Tick {
            state,
            next_due: pacing.due(self.pending.is_some())?,
            decision: pacing.decision,
            service_time,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// Lets a loop that wakes every millisecond look at a window which has a new picture
    /// at each of `pictures`. Returns the times of its looks and of the pictures it took.
    fn watch(pictures: &[Duration], length: Duration) -> (Vec<Duration>, Vec<Duration>) {
        let origin = Instant::now();
        let mut pacing = Pacing::new(StreamFormat::new(60_000, 5_000, false).unwrap(), origin);
        let (mut next, mut looks, mut taken) = (0, Vec::new(), Vec::new());
        let mut at = Duration::ZERO;
        while at < length {
            pacing.record(origin + at, Sample::default()).unwrap();
            if pacing.begin(Sample::default()).unwrap() {
                looks.push(at);
                let there = pictures.partition_point(|picture| *picture <= at);
                pacing.looked(there > next).unwrap();
                if there > next {
                    next = there;
                    taken.push(at);
                }
            }
            at += MS;
        }
        (looks, taken)
    }

    #[test]
    fn a_picture_that_comes_a_moment_late_is_taken_at_once() {
        // Every tenth comes 6 ms late, after its turn began.
        let pictures: Vec<_> = (0..600)
            .map(|n| MS * 16 * n + if n % 10 == 9 { MS * 6 } else { Duration::ZERO })
            .collect();
        let (looks, taken) = watch(&pictures, MS * 16 * 600);
        let longest = taken.windows(2).map(|two| two[1] - two[0]).max().unwrap();
        assert!(longest <= MS * 25, "{longest:?}");
        assert!(taken.len() >= 570, "{}", taken.len());
        assert!(looks.len() < 900, "{}", looks.len());
    }

    #[test]
    fn a_late_loop_keeps_a_fractional_rate_and_never_exceeds_it() {
        let format = StreamFormat::new(59_940, 5_000, false).unwrap();
        let origin = Instant::now();
        let mut pacing = Pacing::new(format, origin);
        let mut turns = 0u32;
        for late in [200, 1_500, 0, 900].into_iter().cycle() {
            let now = pacing.due(false).unwrap() + Duration::from_micros(late);
            if now - origin >= Duration::from_secs(100) {
                break;
            }
            pacing.record(now, Sample::default()).unwrap();
            assert!(pacing.begin(Sample::default()).unwrap());
            pacing.looked(true).unwrap();
            turns += 1;
        }
        assert!((5_985..=5_994).contains(&turns), "{turns}");
    }

    #[test]
    fn a_window_that_stopped_is_soon_left_in_peace() {
        let pictures: Vec<_> = (0..30).map(|n| MS * 17 * n).collect();
        let (looks, taken) = watch(&pictures, Duration::from_secs(5));
        assert_eq!(taken.len(), 30);
        let moving = looks.partition_point(|look| look <= taken.last().unwrap());
        assert!(moving <= 2 * 30, "{moving}");
        // One turn of repeated looks, half a second of the usual 60 a second until it
        // counts as idle, then four a second.
        let after = looks.len() - moving;
        assert!(after <= 9 + 31 + 17, "{after}");
    }
}
