//! GPU-independent state for delivering the final image after a busy ring becomes free,
//! throttling retained snapshot copies, and pacing sustained over-rate swap-chain bursts.

use std::time::{Duration, Instant};

/// Gap since the last published frame above which a published frame is retained immediately,
/// keeping sparse idle desktop updates (clock ticks, clicks, menus) fresh while avoiding any
/// extra full-frame GPU copy during active gaming presentation.
pub const RETAINED_IDLE_GAP: Duration = Duration::from_millis(50);

/// How long a ring that follows or precedes a converting one waits for a new picture before it is
/// seeded with a snapshot older than the last picture of the ring before it.
pub const OLDER_SEED_DELAY: Duration = Duration::from_millis(100);

/// The oldest a snapshot gets in continuous motion while a ring converts, so a sudden return to RGB
/// on a desktop that just became still shows a recent picture.
pub const CONVERTING_SNAPSHOT_AGE: Duration = Duration::from_millis(250);

/// When a new ring may be seeded with the retained snapshot. Continuous motion skips snapshots, so
/// a live switch between RGB and converted output can find an older one. It is published only if the
/// desktop stays still, and never after a picture acquired since the ring changed.
#[derive(Default, Debug)]
pub struct SeedGate {
    /// A converting ring was involved since the last ring opened, also through a clear.
    crossed: bool,
    due: Option<Instant>,
}

impl SeedGate {
    pub fn replacing(&mut self, involves_direct: bool) {
        self.crossed |= involves_direct;
        self.due = None;
    }

    /// The new ring is open. True to seed it at once; otherwise [`Self::take_due`] says when.
    pub fn opened(&mut self, latest: bool, now: Instant) -> bool {
        let wait = std::mem::take(&mut self.crossed) && !latest;
        self.due = wait.then(|| now + OLDER_SEED_DELAY);
        !wait
    }

    /// Windows handed over a newer picture, readable or not.
    pub fn acquired(&mut self) {
        self.due = None;
    }

    pub fn is_waiting(&self) -> bool {
        self.due.is_some()
    }

    /// True once, when the wait is over.
    pub fn take_due(&mut self, now: Instant) -> bool {
        let due = self.due.is_some_and(|due| now >= due);
        if due {
            self.due = None;
        }
        due
    }

    /// The idle wait, shortened so that the seed is not late.
    pub fn wait_ms(&self, now: Instant, idle: u32) -> u32 {
        self.due.map_or(idle, |due| {
            let left = due
                .saturating_duration_since(now)
                .as_micros()
                .div_ceil(1000);
            u32::try_from(left).unwrap_or(idle).clamp(1, idle.max(1))
        })
    }
}

/// Policy deciding whether a `Pushed::Published` frame should also update the driver-owned
/// retained snapshot texture used to seed replacement and reconnect rings.
pub struct RetainedSnapshotPolicy;

impl RetainedSnapshotPolicy {
    /// The extra snapshots of a stream that converts: every picture while a switch to conversion is
    /// being prepared, and one each [`CONVERTING_SNAPSHOT_AGE`] afterwards. RGB alone takes none.
    pub fn converting(
        preparing: bool,
        direct: bool,
        now: Instant,
        last_retained: Option<Instant>,
    ) -> bool {
        preparing
            || direct
                && last_retained.is_none_or(|retained| {
                    now.saturating_duration_since(retained) >= CONVERTING_SNAPSHOT_AGE
                })
    }

    pub fn should_snapshot(
        shape_matches: bool,
        had_pending: bool,
        now: Instant,
        last_published: Option<Instant>,
        last_retained: Option<Instant>,
    ) -> bool {
        if !shape_matches || had_pending {
            return true;
        }
        if last_retained.is_none() {
            return true;
        }
        last_published
            .is_some_and(|published| now.saturating_duration_since(published) >= RETAINED_IDLE_GAP)
    }
}

/// Number of consecutive over-rate acquisitions allowed before direct cadence gating skips
/// excess frames (keeps single clicks, keystrokes, and paired DWM compositions unskipped).
pub const DIRECT_BURST_GRACE: u32 = 2;

/// Stream frame period derived from the host's `W_STREAM_RATE_MHZ` header hint, or `None`
/// when unknown.
pub fn direct_stream_period(stream_rate_mhz: u32) -> Option<Duration> {
    if stream_rate_mhz < 1_000 {
        return None;
    }
    let period_ns = 1_000_000_000_000u64 / u64::from(stream_rate_mhz);
    Some(Duration::from_nanos(
        period_ns.clamp(1_000_000, 100_000_000),
    ))
}

/// How long after a skipped picture none has to follow before motion counts as stopped. A display
/// shows a game's pictures at its own refreshes: at 180 fps on 240 Hz the one after a skipped picture
/// comes a whole period of a 120 fps stream later, give or take what Windows takes to hand it over.
/// Without room for that, nearly every skipped picture would be converted after all.
fn last_picture_wait(period: Duration) -> Duration {
    period + (period / 4).max(Duration::from_millis(2))
}

/// Stream-rate cadence gate for direct-conversion rings on virtual displays running faster
/// than the stream (e.g. `virtual_display_refresh = legacy` at 2× stream rate, 4×, 480 Hz,
/// or 1000 Hz VRR).
///
/// Never delays `IddCxSwapChainFinishedProcessingFrame`: DWM and games still present at the
/// display's full refresh rate, while excess frames between stream ticks skip GPU conversion
/// completely. Uses a bounded phase accumulator (`next_due`) with a small early-arrival lead
/// (`period / 8`, capped at 2 ms) so matched-rate displays and non-integer refresh ratios
/// convert at the full stream rate without stuttering.
///
/// The picture passed over last (`P`, the swap chain's own surface) stays with the driver until
/// Windows hands over a newer one, so it is only remembered ([`Self::hold`]). If none comes for
/// longer than a running game leaves between two ([`last_picture_wait`]), motion stopped on it, and
/// the driver converts it then ([`Self::take_last`]). While
/// pictures keep coming that costs nothing, and nobody has to ask Windows to draw anything again.
#[derive(Debug)]
pub struct DirectCadence<P> {
    last_acquire: Option<Instant>,
    next_due: Option<Instant>,
    fast_streak: u32,
    held: Option<(Instant, P)>,
}

impl<P> Default for DirectCadence<P> {
    fn default() -> Self {
        Self {
            last_acquire: None,
            next_due: None,
            fast_streak: 0,
            held: None,
        }
    }
}

impl<P> DirectCadence<P> {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Windows handed over a newer picture, so the one passed over is no longer the driver's.
    pub fn acquired(&mut self) {
        self.held = None;
    }

    /// Decide whether a newly acquired frame on a direct-conversion ring should be converted
    /// now (`true`) or skipped (`false`) with zero GPU work. A skipped one goes to [`Self::hold`].
    pub fn on_acquire(&mut self, now: Instant, stream_rate_mhz: u32, force_convert: bool) -> bool {
        self.acquired();
        let Some(period) = direct_stream_period(stream_rate_mhz) else {
            self.reset();
            return true;
        };
        let early = (period / 8).min(Duration::from_millis(2));
        let fast = self
            .last_acquire
            .is_some_and(|prev| now.saturating_duration_since(prev) + early < period);
        self.last_acquire = Some(now);
        if fast {
            self.fast_streak = self.fast_streak.saturating_add(1);
        } else {
            self.fast_streak = 0;
        }
        let due_now = self.next_due.is_none_or(|due| now + early >= due);
        if force_convert || self.fast_streak < DIRECT_BURST_GRACE || due_now {
            self.next_due = Some(match self.next_due {
                Some(due) if due_now && now.saturating_duration_since(due) < period => due + period,
                _ => now + period,
            });
            return true;
        }
        false
    }

    /// Remember the picture skipped at `now`, in case that it is the last one.
    pub fn hold(&mut self, now: Instant, stream_rate_mhz: u32, picture: P) {
        self.held = direct_stream_period(stream_rate_mhz)
            .map(|period| (now + last_picture_wait(period), picture));
    }

    /// A conversion attempt did not publish (e.g. ring busy): allow the next frame at once.
    pub fn on_not_published(&mut self) {
        self.next_due = None;
    }

    /// The skipped picture once it turned out to be the last one, to be converted now.
    pub fn take_last(&mut self, now: Instant) -> Option<P> {
        self.held
            .take_if(|(due, _)| now >= *due)
            .map(|(_, picture)| picture)
    }

    /// When [`Self::take_last`] has something to give, from `now`; None while no picture is held.
    pub fn last_due_in(&self, now: Instant) -> Option<Duration> {
        let (due, _) = self.held.as_ref()?;
        Some(due.saturating_duration_since(now))
    }
}

/// Number of consecutive sub-interval acquisitions allowed with zero pacing delay before
/// burst pacing engages (lets paired DWM compositions `<2 ms` apart pass unpaced).
pub const BURST_GRACE: u32 = 2;

/// Maximum wake-up slack after a paced wait for the next acquisition to still count as part
/// of the same sustained burst (covers timer jitter plus one 480 Hz VSync period without
/// keeping burst pacing latched across a slower 60–90 fps game or an idle pause).
pub const PACE_CONTINUE_SLACK: Duration = Duration::from_millis(3);

/// Minimum acquisition interval enforced during sustained over-rate bursts. Active games at
/// `<= 2x stream_fps` never trip this threshold and see zero added latency.
pub fn burst_min_interval(ring_open: bool, stream_rate_mhz: u32) -> Duration {
    if !ring_open {
        return Duration::from_millis(16);
    }
    if stream_rate_mhz >= 1_000 {
        let period_us = 1_000_000_000u64 / u64::from(stream_rate_mhz);
        Duration::from_micros((period_us / 2).clamp(2_000, 8_000))
    } else {
        Duration::from_millis(4)
    }
}

/// Paces sustained over-rate swap-chain bursts (e.g. desktop animations on a 1000 Hz virtual
/// display) after `IddCxSwapChainFinishedProcessingFrame`, without adding latency to idle
/// updates, paired compositions, or games presenting at or below `2x stream_fps`.
#[derive(Default, Debug)]
pub struct BurstPacer {
    last_acquire: Option<Instant>,
    paced_until: Option<Instant>,
    fast_streak: u32,
}

impl BurstPacer {
    pub fn on_frame(
        &mut self,
        acquire_at: Instant,
        finish_at: Instant,
        min_interval: Duration,
    ) -> Duration {
        let previous = self.last_acquire.replace(acquire_at);
        let continue_window = PACE_CONTINUE_SLACK.min(min_interval);
        let fast = previous
            .is_some_and(|prev| acquire_at.saturating_duration_since(prev) < min_interval)
            || self.paced_until.is_some_and(|target| {
                acquire_at.saturating_duration_since(target) < continue_window
            });
        if fast {
            self.fast_streak = self.fast_streak.saturating_add(1);
        } else {
            self.fast_streak = 0;
        }
        if self.fast_streak < BURST_GRACE {
            self.paced_until = None;
            return Duration::ZERO;
        }
        let wait = acquire_at
            .checked_add(min_interval)
            .map_or(Duration::ZERO, |target| {
                target
                    .saturating_duration_since(finish_at)
                    .min(min_interval)
            });
        self.paced_until = (!wait.is_zero()).then(|| finish_at + wait);
        wait
    }

    pub fn on_idle(&mut self) {
        self.fast_streak = 0;
        self.paced_until = None;
    }
}

/// One frame as the swap chain delivered it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub present_qpc: u64,
    pub acquire_qpc: u64,
    pub frame_number: u64,
}

/// What a ring publication did with a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pushed {
    Published,
    /// No slot could be published without waiting for the host.
    Dropped,
    /// The surface is not the ring's size or format; the host rebuilds the ring.
    Mismatch,
    /// The device failed under the copy; the worker exits for a reassignment.
    DeviceLost,
}

/// Metadata for the owned retained texture. Retrying never creates another acquisition or
/// changes its original timing. The worker retries an existing ring only after IddCx reports
/// E_PENDING, so a fresh acquired image always takes precedence. A new ring may also be
/// seeded from the owned image without waiting for a desktop update.
#[derive(Default)]
pub struct PendingFrame {
    current: Option<Frame>,
    pending: bool,
    misses: u32,
}

impl PendingFrame {
    pub fn current(&self) -> Option<Frame> {
        self.current
    }

    pub fn set(&mut self, frame: Frame) {
        self.current = Some(frame);
        self.pending = true;
        self.misses = 0;
    }

    /// Record a frame that has just been published into the active ring while keeping its
    /// retained texture copy and metadata ready to seed a later ring after clear or replace.
    pub fn mark_published(&mut self, frame: Frame) {
        self.current = Some(frame);
        self.pending = false;
        self.misses = 0;
    }

    pub fn clear(&mut self) {
        self.current = None;
        self.pending = false;
        self.misses = 0;
    }

    pub fn is_pending(&self) -> bool {
        self.pending
    }

    /// One nonblocking publication attempt; a successful image is never repeated.
    pub fn retry(&mut self, publish: impl FnOnce(Frame) -> Pushed) -> Option<Pushed> {
        if !self.pending {
            return None;
        }
        let result = publish(self.current?);
        if result == Pushed::Published {
            // The owned texture still holds the latest desktop image. Keep its metadata
            // for a later ring replacement, but never publish it twice into this ring.
            self.pending = false;
            self.misses = 0;
        } else {
            self.misses = (self.misses + 1).min(4);
        }
        Some(result)
    }

    /// Only used while a pending texture fits the current ring. With no pending image (or a
    /// size/format mismatch) the worker retains its ordinary idle wait instead.
    pub fn wait_ms(&self) -> u32 {
        (1 << self.misses).max(2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    const FINAL: Frame = Frame {
        present_qpc: 100,
        acquire_qpc: 110,
        frame_number: 7,
    };

    #[test]
    fn an_older_snapshot_seeds_only_a_desktop_that_stays_still_after_a_switch() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut gate = SeedGate::default();
        // Between RGB rings nothing changes: any snapshot seeds at once.
        gate.replacing(false);
        assert!(gate.opened(false, start));
        assert_eq!(gate.wait_ms(start, 16), 16);
        // The last picture itself is never held back.
        gate.replacing(true);
        assert!(gate.opened(true, start));
        assert!(!gate.is_waiting());
        // An older one waits, and is used once.
        gate.replacing(true);
        assert!(!gate.opened(false, start));
        assert!(!gate.take_due(at(99)));
        assert_eq!(gate.wait_ms(at(50), 16), 16);
        assert_eq!(gate.wait_ms(at(97), 16), 3);
        assert!(gate.take_due(at(100)));
        assert!(!gate.take_due(at(200)));
        // A newer picture ends the wait for good, and so does another ring.
        gate.replacing(true);
        assert!(!gate.opened(false, start));
        gate.acquired();
        assert!(!gate.take_due(at(500)));
        // A clear between the two rings does not hide that one of them converted.
        gate.replacing(true);
        gate.replacing(false);
        assert!(!gate.opened(false, start));
        gate.replacing(false);
        assert!(gate.opened(false, start));
        assert!(!gate.is_waiting());
    }

    #[test]
    fn only_a_converting_stream_takes_extra_snapshots() {
        let start = Instant::now();
        let later = |ms| start + Duration::from_millis(ms);
        let extra = RetainedSnapshotPolicy::converting;
        assert!(!extra(false, false, later(60_000), Some(start)));
        assert!(!extra(false, false, start, None));
        assert!(extra(true, false, start, Some(start)));
        assert!(!extra(false, true, later(249), Some(start)));
        assert!(extra(false, true, later(250), Some(start)));
        assert!(extra(false, true, start, None));
    }

    #[test]
    fn final_static_image_is_published_once_when_a_slot_becomes_free() {
        let mut pending = PendingFrame::default();
        pending.set(FINAL);
        let mut published = Vec::new();
        // No new acquisition or ring generation is needed between these idle passes.
        for available in [false, false, false, true, true] {
            pending.retry(|frame| {
                if available {
                    published.push(frame);
                    Pushed::Published
                } else {
                    Pushed::Dropped
                }
            });
        }
        assert_eq!(published, [FINAL]);
        assert_eq!(pending.current(), Some(FINAL));
        assert!(!pending.is_pending());
    }

    #[test]
    fn newer_acquisition_supersedes_pending_image_and_resets_backoff() {
        let mut pending = PendingFrame::default();
        pending.set(FINAL);
        for expected_wait in [2, 4, 8, 16, 16, 16] {
            assert_eq!(pending.retry(|_| Pushed::Dropped), Some(Pushed::Dropped));
            assert_eq!(pending.wait_ms(), expected_wait);
            assert_eq!(pending.current(), Some(FINAL));
        }
        let newer = Frame {
            present_qpc: 200,
            acquire_qpc: 210,
            frame_number: 8,
        };
        pending.set(newer);
        assert_eq!(pending.wait_ms(), 2);
        assert_eq!(
            pending.retry(|frame| {
                assert_eq!(frame, newer);
                Pushed::Published
            }),
            Some(Pushed::Published)
        );
    }

    #[test]
    fn direct_publication_or_failed_retention_cancels_old_image() {
        let mut pending = PendingFrame::default();
        pending.set(FINAL);
        pending.clear();
        assert_eq!(pending.retry(|_| panic!("old frame was retried")), None);
    }

    #[test]
    fn failure_preserves_original_metadata_for_recovery() {
        let mut pending = PendingFrame::default();
        pending.set(FINAL);
        for failure in [Pushed::Mismatch, Pushed::DeviceLost] {
            assert_eq!(pending.retry(|_| failure), Some(failure));
            assert_eq!(pending.current(), Some(FINAL));
        }
    }

    #[test]
    fn published_owned_image_can_seed_a_replacement_ring() {
        let mut pending = PendingFrame::default();
        pending.set(FINAL);
        assert_eq!(
            pending.retry(|_| Pushed::Published),
            Some(Pushed::Published)
        );
        assert_eq!(
            pending.retry(|_| panic!("same ring was seeded twice")),
            None
        );
        let seed = Frame {
            present_qpc: 500,
            acquire_qpc: 500,
            ..pending.current().expect("owned image survives publication")
        };
        pending.set(seed);
        assert_eq!(
            pending.retry(|frame| {
                assert_eq!(frame, seed);
                Pushed::Published
            }),
            Some(Pushed::Published)
        );
    }

    #[test]
    fn hw_i1_close_idle_and_reopen_preserves_newest_published_frame() {
        let mut pending = PendingFrame::default();
        let frame1 = FINAL;
        let frame2 = Frame {
            present_qpc: 250,
            acquire_qpc: 260,
            frame_number: 8,
        };
        pending.mark_published(frame1);
        pending.mark_published(frame2);
        // Active ring already received frame2; idle retry must NOT duplicate it.
        assert!(!pending.is_pending());
        assert_eq!(
            pending.retry(|_| panic!("idle ring must not re-publish")),
            None
        );

        // Ring closes on disconnect (or fence ring replaced) while desktop stays idle.
        // Metadata for the latest frame survives until a new ring opens and seeds.
        assert_eq!(pending.current(), Some(frame2));

        // Reconnect / replacement ring opens and seeds with fresh timestamps.
        let seed_frame = Frame {
            present_qpc: 900,
            acquire_qpc: 900,
            ..pending
                .current()
                .expect("newest published frame survives close")
        };
        pending.set(seed_frame);
        let mut seeded = Vec::new();
        assert_eq!(
            pending.retry(|frame| {
                seeded.push(frame);
                Pushed::Published
            }),
            Some(Pushed::Published)
        );
        assert_eq!(seeded, [seed_frame]);
        assert!(!pending.is_pending());
        assert_eq!(pending.current(), Some(seed_frame));
    }

    #[test]
    fn retained_snapshot_policy_throttles_continuous_bursts_and_keeps_sparse_updates_fresh() {
        let t0 = Instant::now();
        // First published frame always snapshots (no retained texture yet).
        assert!(RetainedSnapshotPolicy::should_snapshot(
            true, false, t0, None, None
        ));

        // Continuous active presentation (8 ms apart) skips all extra snapshot GPU copies so
        // 60-480 Hz gaming never pays periodic full-frame copies.
        let mut last_pub = t0;
        let mut last_ret = t0;
        let mut snapshots = 1u32;
        for step in 1..=125 {
            let now = t0 + Duration::from_millis(step * 8);
            let take = RetainedSnapshotPolicy::should_snapshot(
                true,
                false,
                now,
                Some(last_pub),
                Some(last_ret),
            );
            last_pub = now;
            if take {
                last_ret = now;
                snapshots += 1;
            }
        }
        assert_eq!(snapshots, 1);

        // Sparse desktop update after >= 50 ms idle gap snapshots immediately.
        let after_gap = last_pub + RETAINED_IDLE_GAP;
        assert!(RetainedSnapshotPolicy::should_snapshot(
            true,
            false,
            after_gap,
            Some(last_pub),
            Some(last_ret),
        ));
        // Just under the idle gap does not snapshot if recently retained.
        let before_gap = last_pub + RETAINED_IDLE_GAP - Duration::from_millis(1);
        assert!(!RetainedSnapshotPolicy::should_snapshot(
            true,
            false,
            before_gap,
            Some(last_pub),
            Some(last_pub),
        ));
    }

    #[test]
    fn retained_snapshot_policy_always_snapshots_on_shape_mismatch_or_pending_dropped_frame() {
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_millis(2);
        // Shape change must snapshot immediately even 2 ms after the previous snapshot.
        assert!(RetainedSnapshotPolicy::should_snapshot(
            false,
            false,
            t1,
            Some(t0),
            Some(t0),
        ));
        // An earlier Dropped frame queued in `pending` MUST be overwritten/cleared by the
        // next Published frame so the stale dropped frame can never retry on E_PENDING.
        assert!(RetainedSnapshotPolicy::should_snapshot(
            true,
            true,
            t1,
            Some(t0),
            Some(t0),
        ));
    }

    #[test]
    fn burst_min_interval_scales_with_stream_rate_and_caps_uncaptured_displays() {
        assert_eq!(burst_min_interval(false, 0), Duration::from_millis(16));
        assert_eq!(
            burst_min_interval(false, 240_000),
            Duration::from_millis(16)
        );
        assert_eq!(burst_min_interval(true, 0), Duration::from_millis(4));
        assert_eq!(burst_min_interval(true, 999), Duration::from_millis(4));
        assert_eq!(burst_min_interval(true, 30_000), Duration::from_millis(8));
        assert_eq!(burst_min_interval(true, 60_000), Duration::from_millis(8));
        assert_eq!(
            burst_min_interval(true, 90_000),
            Duration::from_micros(5_555)
        );
        assert_eq!(
            burst_min_interval(true, 120_000),
            Duration::from_micros(4_166)
        );
        assert_eq!(
            burst_min_interval(true, 144_000),
            Duration::from_micros(3_472)
        );
        assert_eq!(
            burst_min_interval(true, 240_000),
            Duration::from_micros(2_083)
        );
        assert_eq!(burst_min_interval(true, 360_000), Duration::from_millis(2));
        assert_eq!(
            burst_min_interval(true, 1_000_000),
            Duration::from_millis(2)
        );
    }

    #[test]
    fn burst_pacer_allows_paired_compositions_and_games_at_or_below_2x_with_zero_delay() {
        let mut pacer = BurstPacer::default();
        let min_interval = burst_min_interval(true, 60_000); // 8 ms (125 Hz)
        let t0 = Instant::now();

        // Active 120 fps game (8.33 ms spacing) never trips burst pacing.
        for i in 0..20u64 {
            let acq = t0 + Duration::from_micros(i * 8_333);
            let fin = acq + Duration::from_micros(300);
            assert_eq!(pacer.on_frame(acq, fin, min_interval), Duration::ZERO);
        }

        // Paired DWM compositions (< 2 ms apart) followed by idle pass with zero delay.
        pacer.on_idle();
        let pair_start = t0 + Duration::from_secs(1);
        assert_eq!(
            pacer.on_frame(
                pair_start,
                pair_start + Duration::from_micros(300),
                min_interval
            ),
            Duration::ZERO
        );
        assert_eq!(
            pacer.on_frame(
                pair_start + Duration::from_millis(1),
                pair_start + Duration::from_micros(1_300),
                min_interval
            ),
            Duration::ZERO
        );
        pacer.on_idle();
        assert_eq!(
            pacer.on_frame(
                pair_start + Duration::from_millis(2),
                pair_start + Duration::from_micros(2_300),
                min_interval
            ),
            Duration::ZERO
        );
    }

    #[test]
    fn burst_pacer_sustains_pacing_through_continuous_burst_and_resets_on_idle() {
        let mut pacer = BurstPacer::default();
        let min_interval = burst_min_interval(true, 60_000); // 8 ms
        let t0 = Instant::now();

        // First two fast frames use BURST_GRACE (0 ms delay).
        assert_eq!(
            pacer.on_frame(t0, t0 + Duration::from_micros(400), min_interval),
            Duration::ZERO
        );
        assert_eq!(
            pacer.on_frame(
                t0 + Duration::from_millis(1),
                t0 + Duration::from_micros(1_400),
                min_interval
            ),
            Duration::ZERO
        );
        // Third fast frame triggers pacing for the remainder of min_interval.
        let acq3 = t0 + Duration::from_millis(2);
        let fin3 = acq3 + Duration::from_micros(400);
        let wait3 = pacer.on_frame(acq3, fin3, min_interval);
        assert_eq!(wait3, Duration::from_micros(7_600));

        // Immediately after waking from the paced wait without hitting E_PENDING,
        // the burst is still active so frame 4 stays paced instead of resetting streak.
        let acq4 = fin3 + wait3 + Duration::from_micros(200);
        let fin4 = acq4 + Duration::from_micros(400);
        let wait4 = pacer.on_frame(acq4, fin4, min_interval);
        assert_eq!(wait4, Duration::from_micros(7_600));

        // Slow frame processing (>= min_interval) yields zero extra wait.
        let acq5 = fin4 + wait4 + Duration::from_micros(100);
        let fin5 = acq5 + min_interval + Duration::from_millis(1);
        assert_eq!(pacer.on_frame(acq5, fin5, min_interval), Duration::ZERO);

        // Idle resets the streak so the next burst gets fresh grace.
        pacer.on_idle();
        let acq6 = fin5 + Duration::from_millis(1);
        assert_eq!(
            pacer.on_frame(acq6, acq6 + Duration::from_micros(300), min_interval),
            Duration::ZERO
        );
    }

    #[test]
    fn burst_pacer_caps_480hz_bursts_without_epending_reset_and_exits_for_90fps_games() {
        let mut pacer = BurstPacer::default();
        let min_interval = burst_min_interval(true, 60_000); // 8 ms (125 Hz cap)
        let t0 = Instant::now();

        // 480 Hz VRR VSyncs arrive 2.08 ms apart while GPU copy takes 0.3 ms (so the swap-chain
        // loop hits E_PENDING between every frame and does NOT call on_idle).
        let acq1 = t0;
        assert_eq!(
            pacer.on_frame(acq1, acq1 + Duration::from_micros(300), min_interval),
            Duration::ZERO
        );
        let acq2 = t0 + Duration::from_micros(2_083);
        assert_eq!(
            pacer.on_frame(acq2, acq2 + Duration::from_micros(300), min_interval),
            Duration::ZERO
        );
        let acq3 = t0 + Duration::from_micros(4_166);
        let fin3 = acq3 + Duration::from_micros(300);
        let wait3 = pacer.on_frame(acq3, fin3, min_interval);
        assert_eq!(wait3, Duration::from_micros(7_700));

        // Next 480 Hz VSync arrives ~2.08 ms after the paced wait completes: still in burst.
        let acq4 = fin3 + wait3 + Duration::from_micros(2_083);
        let fin4 = acq4 + Duration::from_micros(300);
        let wait4 = pacer.on_frame(acq4, fin4, min_interval);
        assert_eq!(wait4, Duration::from_micros(7_700));

        // Burst ends and a 90 fps game (11.1 ms frame spacing) takes over without on_idle():
        // arrival is 3.1 ms past paced_until (>= PACE_CONTINUE_SLACK), so pacing exits cleanly.
        let acq5 = acq4 + Duration::from_micros(11_111);
        let fin5 = acq5 + Duration::from_micros(300);
        assert_eq!(pacer.on_frame(acq5, fin5, min_interval), Duration::ZERO);
    }

    #[test]
    fn direct_cadence_passes_matched_slower_unknown_and_short_bursts_unskipped() {
        let t0 = Instant::now();
        let mut cadence = DirectCadence::<()>::default();
        // Unknown stream rate converts every frame.
        for i in 0..10u64 {
            assert!(cadence.on_acquire(t0 + Duration::from_millis(i * 4), 0, false));
        }
        // Matched 60 Hz display for 60 fps stream with +/-1.5 ms jitter skips nothing.
        cadence.reset();
        let jitters_us = [0i64, -1_500, 1_200, -1_000, 800, -1_400, 1_500, 0];
        for (i, jitter) in jitters_us.iter().enumerate() {
            let nominal = (i as i64) * 16_667 + jitter;
            let at = t0 + Duration::from_micros(nominal.max(0) as u64);
            assert!(
                cadence.on_acquire(at, 60_000, false),
                "matched 60 Hz frame {i} skipped"
            );
        }
        // Slower 45 fps game on 120 Hz display for 60 fps stream skips nothing.
        cadence.reset();
        for i in 0..20u64 {
            assert!(cadence.on_acquire(t0 + Duration::from_micros(i * 22_222), 60_000, false));
        }
        // Short click / paired DWM composition after idle passes within DIRECT_BURST_GRACE.
        cadence.reset();
        assert!(cadence.on_acquire(t0, 60_000, false));
        assert!(cadence.on_acquire(t0 + Duration::from_millis(2), 60_000, false));
    }

    #[test]
    fn direct_cadence_gates_integer_and_fractional_over_rate_displays_to_stream_rate() {
        let t0 = Instant::now();
        // Run 1 second of steady presentation (after grace) for each (display_hz, stream_mhz).
        for (display_hz, stream_mhz, expected_min, expected_max) in [
            (120u64, 60_000u32, 59u32, 62u32), // legacy 2x: ~50% saved
            (240, 60_000, 59, 62),             // 4x: ~75% saved
            (480, 60_000, 59, 62),             // 480 Hz: ~87.5% saved
            (1000, 60_000, 59, 62),            // VRR 1000 Hz burst: ~94% saved
            (240, 120_000, 118, 123),          // legacy 2x at 120 fps: ~50% saved
            (90, 60_000, 59, 62),              // 1.5x non-integer: never drops to 45 fps
            (120, 90_000, 88, 92),             // 1.33x non-integer: never drops to 60 fps
            (144, 60_000, 59, 62),             // 2.4x non-integer: exact 60 fps
            (144, 90_000, 88, 92),             // 1.6x non-integer: exact 90 fps
            (75, 60_000, 59, 62),              // 75 fps game on 1000 Hz VRR: exact 60 fps
        ] {
            let mut cadence = DirectCadence::<()>::default();
            let step_ns = 1_000_000_000u64 / display_hz;
            let total = display_hz;
            let mut converted = 0u32;
            for i in 0..total {
                let at = t0 + Duration::from_nanos(i * step_ns);
                if cadence.on_acquire(at, stream_mhz, false) {
                    converted += 1;
                }
            }
            assert!(
                (expected_min..=expected_max).contains(&converted),
                "{display_hz} Hz / {stream_mhz} mHz converted {converted} of {total} \
                 (expected {expected_min}..={expected_max})"
            );
            assert!(
                u64::from(converted) < total,
                "{display_hz} Hz / {stream_mhz} mHz did not skip excess frames"
            );
        }
    }

    /// Plays pictures `gaps_us` apart to a cadence as the worker does. Returns what it converted:
    /// a picture's number, when it did, and whether that was the last one after motion stopped.
    fn play(rate_mhz: u32, gaps_us: impl Iterator<Item = u64>) -> Vec<(usize, u64, bool)> {
        let start = Instant::now();
        let at = |us| start + Duration::from_micros(us);
        let mut cadence = DirectCadence::default();
        let mut converted = Vec::new();
        let mut now = 0;
        let idle = |cadence: &mut DirectCadence<usize>, from: u64, to: u64| {
            let mut found = Vec::new();
            let mut us = from;
            while us < to {
                if let Some(picture) = cadence.take_last(at(us)) {
                    found.push((picture, us, true));
                }
                us += 100;
            }
            found
        };
        for (number, gap) in gaps_us.enumerate() {
            converted.extend(idle(&mut cadence, now, now + gap));
            now += gap;
            cadence.acquired();
            if cadence.on_acquire(at(now), rate_mhz, false) {
                converted.push((number, now, false));
            } else {
                cadence.hold(at(now), rate_mhz, number);
            }
        }
        converted.extend(idle(&mut cadence, now, now + 1_000_000));
        converted
    }

    #[test]
    fn a_running_game_faster_than_the_stream_never_has_a_skipped_picture_taken_for_the_last() {
        // Issue #500: a 150 fps game beside a 120 fps stream was taken to have stopped at every
        // skipped picture, because the next one came after the stream's tick.
        for (game_us, rate_mhz) in [
            (6_667, 120_000),
            (7_100, 120_000),
            (4_167, 120_000),
            (2_083, 120_000),
            (10_000, 80_000),
            (8_333, 60_000),
            (13_333, 60_000),
        ] {
            // Up to 0.2 ms early or late, as the display delivers them.
            let gaps = (0..400u64).map(|i| game_us - 200 + (i * 7919) % 400);
            let converted = play(rate_mhz, gaps);
            let stopped: Vec<_> = converted.iter().filter(|(.., last)| *last).collect();
            assert!(
                stopped.len() <= 1,
                "{game_us} us at {rate_mhz} mHz: {stopped:?}"
            );
            // Skipping still happens, and what it stopped on arrives.
            assert!(converted.len() < 400, "{game_us} us at {rate_mhz} mHz");
            assert_eq!(converted.last().unwrap().0, 399);
        }
    }

    #[test]
    fn a_game_between_the_rates_of_stream_and_display_keeps_its_skipped_pictures_skipped() {
        // A display shows such a game's pictures at its own refreshes, one or two of them apart. The
        // picture after a skipped one can then come a whole stream period later, or a little after.
        for (display_hz, game_fps, rate_mhz) in [
            (240u64, 180u64, 120_000),
            (240, 200, 120_000),
            (120, 90, 60_000),
            (120, 100, 60_000),
        ] {
            let shown = |n: u64| (n * display_hz).div_ceil(game_fps) * 1_000_000 / display_hz;
            let came = |n: u64| 10_000 + shown(n) + (n * 7919) % 600 - 300;
            let gaps = (1..=600).map(|n| came(n) - came(n - 1));
            let converted = play(rate_mhz, gaps);
            let stopped = converted.iter().filter(|(.., last)| *last).count();
            let case = (game_fps, display_hz, rate_mhz);
            assert!(stopped <= 1, "{case:?}: {stopped} taken for the last");
            // The stream's share of the game's pictures, and one in ten more at the most.
            let share = 600 * u64::from(rate_mhz) / 1_000 / game_fps;
            let count = converted.len() as u64;
            assert!(count <= share + share / 10, "{case:?}: {count} converted");
            assert_eq!(converted.last().unwrap().0, 599, "{case:?}");
        }
    }

    #[test]
    fn the_last_picture_arrives_once_wherever_motion_stops() {
        for stop in 3..40 {
            let converted = play(120_000, (0..stop).map(|_| 4_167));
            let (number, at, last) = *converted.last().unwrap();
            assert_eq!(number, stop - 1, "stopped after {stop} pictures");
            // A stream period and its headroom (and the test's own step) after Windows gave it.
            assert!(at <= stop as u64 * 4_167 + 8_333 + 2_084 + 100);
            assert_eq!(converted.iter().filter(|(n, ..)| *n == number).count(), 1);
            assert_eq!(
                converted.iter().filter(|(.., last)| *last).count(),
                usize::from(last)
            );
        }
    }

    #[test]
    fn a_skipped_picture_is_let_go_as_soon_as_windows_hands_over_the_next() {
        let start = Instant::now();
        let at = |us| start + Duration::from_micros(us);
        let surface = std::rc::Rc::new(());
        let mut cadence = DirectCadence::default();
        assert!(cadence.on_acquire(at(0), 60_000, false));
        assert!(cadence.on_acquire(at(8_333), 60_000, false));
        assert!(!cadence.on_acquire(at(16_667), 60_000, false));
        cadence.hold(at(16_667), 60_000, surface.clone());
        assert_eq!(std::rc::Rc::strong_count(&surface), 2);
        // The worker wakes a quarter of a stream period after a whole one without a newer picture.
        let left = cadence.last_due_in(at(17_000)).unwrap();
        assert!(left.abs_diff(Duration::from_micros(20_500)) < Duration::from_micros(2));
        assert!(cadence.take_last(at(37_000)).is_none());
        // A picture that can't be converted lets go of it as well.
        cadence.acquired();
        assert_eq!(std::rc::Rc::strong_count(&surface), 1);
        assert!(cadence.take_last(at(90_000)).is_none());
        assert!(cadence.last_due_in(at(90_000)).is_none());
        // So does a ring that closes.
        cadence.hold(at(90_000), 60_000, surface.clone());
        cadence.reset();
        assert_eq!(std::rc::Rc::strong_count(&surface), 1);
        // A stream of unknown rate skips nothing and holds nothing.
        cadence.hold(at(100_000), 0, surface.clone());
        assert_eq!(std::rc::Rc::strong_count(&surface), 1);
    }

    #[test]
    fn a_failed_publication_lets_the_next_picture_convert_at_once() {
        let start = Instant::now();
        let at = |us| start + Duration::from_micros(us);
        let mut cadence = DirectCadence::<()>::default();
        assert!(cadence.on_acquire(at(0), 60_000, false));
        assert!(cadence.on_acquire(at(4_000), 60_000, false));
        assert!(!cadence.on_acquire(at(8_000), 60_000, false));
        assert!(cadence.on_acquire(at(10_000), 60_000, true));
        cadence.on_not_published();
        assert!(cadence.on_acquire(at(12_000), 60_000, false));
    }
}
