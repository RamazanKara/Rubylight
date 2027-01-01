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

/// How often a window is looked at that announces its pictures and has none. The look also
/// notices that the window is gone, and counts the time until it is idle.
const QUIET_LOOK: Duration = Duration::from_millis(250);

pub(super) struct Pacing {
    pub(super) format: StreamFormat,
    governor: WorkstationGovernor,
    custom: bool,
    cadence: Cadence,
    origin: Instant,
    last_tick: Instant,
    last_attempt: Option<Duration>,
    /// The window says when it has a new picture, and it has none.
    quiet: bool,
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
            custom: false,
            decision,
            origin,
            last_tick: origin,
            last_attempt: None,
            quiet: false,
            cadence: Cadence::default(),
            activity: Activity::NONE,
            discontinuous: false,
            service: None,
            poll_due: None,
        }
    }

    fn set_choices(&mut self, choices: UserChoices) {
        self.custom = true;
        self.governor.set_choices(choices);
        self.decision = self.governor.current_decision();
    }

    fn video_limits(&self) -> rubylight_native_api::workstation::VideoLimits {
        use rubylight_native_api::workstation::{VideoLimits, VideoProfile};
        let profile = if self.custom {
            VideoProfile::Custom
        } else {
            match self.governor.profile() {
                Profile::Balanced => VideoProfile::Balanced,
                Profile::ProtectLocalGaming => VideoProfile::ProtectLocalGaming,
                Profile::WorkstationPriority => VideoProfile::WorkstationPriority,
                Profile::Custom(_) => VideoProfile::Custom,
            }
        };
        VideoLimits {
            profile,
            target_fps: self.decision.target_fps,
            target_bitrate_kbps: self.decision.target_bitrate_kbps,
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
        if self.quiet
            && let Some(last) = self.last_attempt
        {
            deadline = deadline.max(last.saturating_add(QUIET_LOOK));
        }
        self.origin.checked_add(deadline).ok_or_else(unavailable)
    }

    /// What the window said about its next picture. Its word starts a turn at once if the
    /// rate allows it, also after a long rest. `wanted`: a viewer needs a picture anyway.
    fn hear(&mut self, arrived: Option<bool>, wanted: bool) {
        self.quiet = arrived == Some(false) && !wanted;
        self.activity.content_changed |= arrived == Some(true);
    }

    fn begin(&mut self, mut sample: Sample) -> Result<bool, CoordinatorError> {
        if self.last_tick < self.due(false)? {
            return Ok(false);
        }
        let elapsed = self.last_tick - self.origin;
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

    /// The look that `begin` allowed found a new picture. That interrupts any period of
    /// unchanged content. Preserve a load decision unless we actually woke from idle.
    fn found(&mut self) -> Result<(), CoordinatorError> {
        let activity = Activity {
            content_changed: true,
            ..Activity::NONE
        };
        let wake = self
            .governor
            .wake(self.last_tick - self.origin, activity)
            .map_err(|_| unavailable())?;
        if self.decision.action == CaptureAction::SkipDuplicate {
            self.decision = wake;
        }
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
        pacing.set_choices(choices);
        Ok(())
    }

    /// An async encoder has an outstanding picture and the next poll
    /// already fell due while waiting for the coordinator.
    pub fn poll_due(&self, now: Instant) -> bool {
        self.pending.is_some() && self.next_tick().is_ok_and(|at| at <= now)
    }

    pub fn next_tick(&self) -> Result<Instant, CoordinatorError> {
        self.pacing
            .as_ref()
            .ok_or_else(stale)?
            .due(self.pending.is_some())
    }

    /// [`Self::next_tick`] for a loop that calls [`Self::tick`] only when that time has come.
    /// Hears the window first, whose word that it has a new picture ends the rest.
    pub fn next_tick_or_news(&mut self) -> Result<Instant, CoordinatorError> {
        if self.pending.is_none()
            && let (Some(source), Some(pacing)) = (&mut self.source, &mut self.pacing)
            // An empty look clears quiet, but the governor can still be waiting
            // a full idle interval. The next picture can cut that wait short.
            && (pacing.quiet || pacing.decision.action == CaptureAction::SkipDuplicate)
        {
            let arrived = source.arrived().map_err(CoordinatorError::Provider)?;
            pacing.hear(arrived, self.request_key);
        }
        self.next_tick()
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
        self.run_tick_unlocked(&mut host, || now, sample, MAX_BITRATE_KBPS)
    }

    pub(super) fn advance_paced_unlocked<P: WorkstationProvider, L: CoordinatorLock<P>>(
        &mut self,
        lock: &mut L,
        bitrate: u32,
    ) -> Result<bool, CoordinatorError> {
        self.run_tick_unlocked(lock, Instant::now, Sample::default(), bitrate)
            .map(|tick| tick.state == TickState::Picture)
    }

    fn run_tick_unlocked<P: WorkstationProvider, L: CoordinatorLock<P>>(
        &mut self,
        lock: &mut L,
        clock: impl FnOnce() -> Instant,
        sample: Sample,
        limit: u32,
    ) -> Result<Tick, CoordinatorError> {
        let result = self.scheduled_step_unlocked(lock, clock, sample, limit);
        if result.is_err() {
            self.retire_locked(lock);
        }
        result
    }

    fn scheduled_step_unlocked<P: WorkstationProvider, L: CoordinatorLock<P>>(
        &mut self,
        lock: &mut L,
        clock: impl FnOnce() -> Instant,
        sample: Sample,
        limit: u32,
    ) -> Result<Tick, CoordinatorError> {
        // Read a cached worker count only once a minute, outside the coordinator lock.
        if let (Some(rates), Some(pacing)) = (&mut self.rates, &self.pacing)
            && rates.due(pacing.last_tick)
        {
            let updates = self.source.as_ref().and_then(WindowSource::windows_updates);
            rates.report(pacing.last_tick, updates, pacing.target_fps());
        }
        // Before the lock: the window's input may be using the same pipe.
        let arrived = match &mut self.source {
            Some(source) if self.pending.is_none() => {
                source.arrived().map_err(CoordinatorError::Provider)?
            }
            _ => None,
        };
        let (now, polling, budget) = {
            let mut host = lock.lock().map_err(CoordinatorError::Provider)?;
            if limit == 0 {
                return Err(stale());
            }
            self.validate_live(&mut host)?;
            let polling = self.pending.is_some();
            let wanted = self.request_key;
            let pacing = self.pacing.as_mut().ok_or_else(stale)?;
            // A synchronous control block can outlast the next deadline.
            // Observe the live clock after waiting for the coordinator.
            let now = clock();
            if self.rates.is_none()
                && host.presentation_target()
                    == Some(crate::workstation::PresentationTarget::Desktop)
            {
                self.rates = Some(super::rates::Rates::new(now));
            }
            pacing.record(now, sample)?;
            if !polling {
                pacing.hear(arrived, wanted);
            }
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
            let mut limits = pacing.video_limits();
            limits.target_bitrate_kbps = limits.target_bitrate_kbps.min(limit);
            host.video_limits = Some((self.surface.publisher.id, limits));
            (now, polling, limits.target_bitrate_kbps)
        };
        // No wait or external call since validate_live above. The tick
        // already retires a failed feed, including a failed worker poll.
        let ready = self.step_validated(lock, budget)?;
        let pacing = self.pacing.as_mut().ok_or_else(stale)?;
        pacing.poll_due = None;
        // What was there is seen. The next tick asks for news.
        pacing.quiet = false;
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
        if !polling && state != TickState::Idle {
            pacing.found()?;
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

    #[test]
    fn video_limits_report_the_accepted_rate_and_profile_after_caps() {
        use rubylight_native_api::workstation::VideoProfile;
        let format = StreamFormat::new(60_000, 30_000, false).unwrap();
        let mut pacing = Pacing::new(format, Instant::now());
        assert_eq!(pacing.video_limits().profile, VideoProfile::Balanced);
        pacing.governor.set_profile(Profile::ProtectLocalGaming);
        pacing.decision = pacing.governor.current_decision();
        assert_eq!(
            pacing.video_limits().profile,
            VideoProfile::ProtectLocalGaming
        );
        pacing.set_choices(UserChoices {
            max_fps: Some(120),
            max_bitrate_kbps: Some(18_000),
            ..Default::default()
        });
        let limited = pacing.video_limits();
        assert_eq!(limited.profile, VideoProfile::Custom);
        assert_eq!(limited.target_fps, 60);
        assert_eq!(limited.target_bitrate_kbps, 18_000);
        pacing.set_choices(UserChoices {
            max_fps: Some(50),
            ..Default::default()
        });
        assert_eq!(pacing.video_limits().target_fps, 50);
    }

    /// Lets a loop that wakes every millisecond attend to a window which has a new picture
    /// at each of `pictures`, and says so if it `tells`. Returns the times of its looks and
    /// of the pictures it took.
    fn watch(
        tells: bool,
        pictures: &[Duration],
        length: Duration,
    ) -> (Vec<Duration>, Vec<Duration>) {
        let origin = Instant::now();
        let mut pacing = Pacing::new(StreamFormat::new(60_000, 5_000, false).unwrap(), origin);
        let (mut next, mut looks, mut taken) = (0, Vec::new(), Vec::new());
        let mut at = Duration::ZERO;
        while at < length {
            let there = pictures.partition_point(|picture| *picture <= at);
            pacing.record(origin + at, Sample::default()).unwrap();
            pacing.hear(tells.then_some(there > next), false);
            if pacing.begin(Sample::default()).unwrap() {
                looks.push(at);
                if there > next {
                    pacing.found().unwrap();
                    next = there;
                    taken.push(at);
                }
            }
            at += MS;
        }
        (looks, taken)
    }

    fn longest_gap(times: &[Duration]) -> Duration {
        times.windows(2).map(|two| two[1] - two[0]).max().unwrap()
    }

    #[test]
    fn a_picture_that_comes_a_moment_late_is_taken_at_once_and_nobody_looks_for_it() {
        // Every tenth comes 6 ms late, after its turn began.
        let pictures: Vec<_> = (0..600)
            .map(|n| MS * 17 * n + if n % 10 == 9 { MS * 6 } else { Duration::ZERO })
            .collect();
        let (looks, taken) = watch(true, &pictures, MS * 17 * 600);
        assert!(longest_gap(&taken) <= MS * 24, "{:?}", longest_gap(&taken));
        assert!(taken.len() >= 595, "{}", taken.len());
        assert_eq!(looks, taken);
    }

    #[test]
    fn a_session_that_windows_draws_half_as_often_costs_one_look_a_picture() {
        // Windows draws a remote session every other tick of 64 a second.
        let pictures: Vec<_> = (0..320)
            .map(|n| Duration::from_micros(31_250) * n)
            .collect();
        let (looks, taken) = watch(true, &pictures, Duration::from_secs(10));
        assert_eq!(taken.len(), 320);
        assert_eq!(looks, taken);
        assert!(longest_gap(&taken) <= MS * 32);
    }

    #[test]
    fn a_window_that_changes_faster_than_its_limit_is_taken_at_an_even_rate() {
        let pictures: Vec<_> = (0..2_000).map(|n| MS * 5 * n).collect();
        let (looks, taken) = watch(true, &pictures, Duration::from_secs(10));
        assert!((595..=601).contains(&taken.len()), "{}", taken.len());
        assert_eq!(looks, taken);
        assert!(longest_gap(&taken) <= MS * 18);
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
            pacing.found().unwrap();
            turns += 1;
        }
        assert!((5_985..=5_994).contains(&turns), "{turns}");
    }

    #[test]
    fn a_window_that_stopped_is_left_in_peace_and_its_next_change_is_taken_at_once() {
        let mut pictures: Vec<_> = (0..30).map(|n| MS * 17 * n).collect();
        let change = Duration::from_millis(4_321);
        pictures.push(change);
        let (looks, taken) = watch(true, &pictures, Duration::from_secs(5));
        assert_eq!(taken.len(), 31);
        assert_eq!(taken[30], change);
        // Nothing but the rare looks that notice a closed window.
        let rest = looks.iter().filter(|look| **look > taken[29]).count() - 1;
        assert!((15..=18).contains(&rest), "{rest}");
    }

    #[test]
    fn a_window_that_cannot_tell_is_looked_at_in_every_turn() {
        let pictures: Vec<_> = (0..300).map(|n| MS * 17 * n).collect();
        let (looks, taken) = watch(false, &pictures, MS * 17 * 300);
        assert!(looks.len() >= 300 && taken.len() >= 290, "{}", taken.len());
    }

    #[test]
    fn a_viewer_that_needs_a_picture_does_not_wait_for_the_window_to_change() {
        let origin = Instant::now();
        let mut pacing = Pacing::new(StreamFormat::new(60_000, 5_000, false).unwrap(), origin);
        let mut look = |at: Duration, wanted: bool| {
            pacing.record(origin + at, Sample::default()).unwrap();
            pacing.hear(Some(false), wanted);
            pacing.begin(Sample::default()).unwrap()
        };
        assert!(look(Duration::ZERO, true));
        assert!(!look(MS * 20, false));
        assert!(look(MS * 21, true));
    }
}
