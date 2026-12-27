//! How long a virtual display's pictures need from Windows' hands into the host's textures,
//! sampled for the log.
//!
//! What D3D12 ([`crate::display_swap_chain`]) costs or gains differs from card to card. The log, and
//! with it a problem report, says which queue a display's pictures were copied on, how long they took
//! in all, and how long the card itself worked on them, so a report about a slow card can be told from
//! any other slow stream.
//!
//! The card's own time also sends a display back to D3D11 where copying is far too slow
//! ([`SlowCopies`]). The time in all cannot do that: beside a full card it is long with any swap chain.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// One picture is timed this often, which is enough for the log and nothing for the card.
pub const EVERY: Duration = Duration::from_millis(250);
/// How long a copy is waited for.
pub const LONGEST: Duration = Duration::from_millis(250);
/// How often the log hears about it, besides the end of the capture.
pub const REPORT: Duration = Duration::from_secs(30);

/// A copy that keeps the card itself busy for longer than this is far too slow, up to a 4K HDR
/// picture ([`slow`]).
const SLOW: Duration = Duration::from_millis(8);
/// Graphics that share the PC's memory get this many times as much. Fast ones need about 2 ms for a
/// picture, but the memory decides: with old or single modules it is several times that, more beside
/// a game, and D3D11 copies through the same memory.
const SHARED_MEMORY: u32 = 3;
const UP_TO_BYTES: u64 = 3840 * 2160 * 8;
/// The same for a picture of `bytes`, on a card that has the PC's memory (`shared_memory`) or its own.
/// A larger one gets as much more time as it is larger: 8K HDR on graphics built into a processor is
/// slow, and D3D11 would copy it no faster.
pub fn slow(bytes: u64, shared_memory: bool) -> Duration {
    let limit = SLOW * if shared_memory { SHARED_MEMORY } else { 1 };
    limit.mul_f64((bytes as f64 / UP_TO_BYTES as f64).max(1.))
}

/// The first copies of a display can take most of a second on a card that copies normally afterwards.
const FIRST: usize = 8;
/// So many looks are judged together, one each [`EVERY`] at most: five seconds.
const WINDOW: usize = 20;
/// So many of them have to be slow. One that hangs, or a few in a loading screen, say nothing.
const MANY: usize = 15;
/// A look says nothing about the last pictures any more after this.
const OLD: Duration = Duration::from_secs(10);
/// The copies have to fill at least this part of the time. A card with little to do clocks its memory
/// down, so on a desktop where a picture changes now and then a copy can take long and harm nobody.
/// Copies of 28 ms (issue #370) fill 84 % of it at 30 pictures a second, and all of it at 60.
const SHARE: f64 = 0.25;

/// Notices a card that copies far too slowly, by the time it worked on the copies alone.
#[derive(Debug, Default)]
pub struct SlowCopies {
    /// When the last new copy was looked at, and its number.
    last: Option<(Instant, u32)>,
    seen: usize,
    window: VecDeque<(Instant, Duration)>,
    said: bool,
}
impl SlowCopies {
    /// At `now` the driver's newest finished copy is number `count`, and the card worked on it for
    /// `ran`, where more than `limit` is too slow. Says once that this card is, with the middle of its
    /// last copies.
    pub fn see(
        &mut self,
        now: Instant,
        count: u32,
        ran: Duration,
        limit: Duration,
    ) -> Option<Duration> {
        if self.said || self.last.is_some_and(|(_, last)| last == count) {
            return None;
        }
        let last = self.last.replace((now, count));
        if last.is_some_and(|(_, last)| last > count) {
            // A new start of the driver's queue: its first copies are slow again, and what the one
            // before it did says nothing about it.
            self.seen = 0;
            self.window.clear();
        }
        self.seen += 1;
        if self.seen <= FIRST {
            return None;
        }
        let (before, first) = last?;
        let time = now.saturating_duration_since(before);
        let busy = ran.as_secs_f64() * f64::from(count - first) >= time.as_secs_f64() * SHARE;
        let slow = ran > limit && busy;
        if self.window.len() == WINDOW {
            self.window.pop_front();
        }
        // What was slow and too rare to matter counts as a quick one.
        self.window
            .push_back((now, if slow { ran } else { Duration::ZERO }));
        self.window
            .retain(|(at, _)| now.saturating_duration_since(*at) <= OLD);
        let mut slow: Vec<_> = self.window.iter().map(|(_, ran)| *ran).collect();
        slow.retain(|ran| !ran.is_zero());
        if self.window.len() < WINDOW || slow.len() < MANY {
            return None;
        }
        self.said = true;
        slow.sort_unstable();
        slow.get(slow.len() / 2).copied()
    }
}

/// The pictures timed since the last line in the log.
#[derive(Debug, Default)]
pub struct CopyTimes {
    took: Vec<Duration>,
    /// How long the card itself worked on a copy, where the driver says.
    ran: Vec<Duration>,
    unfinished: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Summary {
    pub pictures: usize,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub max_ms: f64,
    /// The card's own work on a copy; 0 where the driver doesn't say.
    pub ran_p50_ms: f64,
    pub ran_max_ms: f64,
    /// Copies that were not done after [`LONGEST`]. They are in no other figure.
    pub unfinished: usize,
}

impl Summary {
    /// Whether the pictures waited for their turn on the card for longer than one refresh of the
    /// display, although the card copies them quickly. No other swap chain would help, so this is for
    /// the log alone.
    pub fn waits(&self, refresh: Duration) -> bool {
        self.pictures >= WINDOW
            && self.ran_p50_ms > 0.
            && self.p50_ms > refresh.as_secs_f64() * 1000.
            && self.ran_p50_ms < self.p50_ms / 4.
    }
}

impl CopyTimes {
    /// One picture's copy; `None` when it did not finish in time.
    pub fn add(&mut self, took: Option<Duration>) {
        match took {
            Some(took) => self.took.push(took),
            None => self.unfinished += 1,
        }
    }

    /// How long the card worked on one copy.
    pub fn add_run(&mut self, ran: Duration) {
        self.ran.push(ran);
    }

    /// What the log says about the pictures since the last call; `None` without any.
    pub fn take(&mut self) -> Option<Summary> {
        let Self {
            mut took,
            mut ran,
            unfinished,
        } = std::mem::take(self);
        if took.is_empty() && unfinished == 0 {
            return None;
        }
        took.sort_unstable();
        ran.sort_unstable();
        let at = |times: &[Duration], percent: usize| {
            let rank = (times.len() * percent).div_ceil(100).max(1);
            times
                .get(rank - 1)
                .map_or(0., |time| (time.as_secs_f64() * 1e5).round() / 100.)
        };
        Some(Summary {
            pictures: took.len(),
            p50_ms: at(&took, 50),
            p95_ms: at(&took, 95),
            max_ms: at(&took, 100),
            ran_p50_ms: at(&ran, 50),
            ran_max_ms: at(&ran, 100),
            unfinished,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_hears_of_every_picture_once_and_of_copies_that_never_ended() {
        let mut times = CopyTimes::default();
        assert_eq!(times.take(), None);
        // One slow copy in a hundred moves the longest time, not the others.
        for micros in (1..=99).map(|n| n * 10).chain([40_126]) {
            times.add(Some(Duration::from_micros(micros)));
        }
        times.add(None);
        for micros in [300, 200, 5_000] {
            times.add_run(Duration::from_micros(micros));
        }
        assert_eq!(
            times.take(),
            Some(Summary {
                pictures: 100,
                p50_ms: 0.5,
                p95_ms: 0.95,
                max_ms: 40.13,
                ran_p50_ms: 0.3,
                ran_max_ms: 5.,
                unfinished: 1,
            })
        );
        assert_eq!(times.take(), None);
        // A copy queue that hangs from the start still gets its line.
        times.add(None);
        assert_eq!(
            times.take().map(|all| (all.pictures, all.unfinished)),
            Some((0, 1))
        );
    }

    /// On which look a card is told to be too slow that is looked at every `every`, with `copies` more
    /// of them each time that took these milliseconds.
    fn told_at(every: Duration, copies: u32, ms: impl IntoIterator<Item = f64>) -> Vec<usize> {
        let mut slow = SlowCopies::default();
        let start = Instant::now();
        let see = |(index, ms): (usize, f64)| {
            let ran = Duration::from_secs_f64(ms / 1000.);
            slow.see(
                start + every * index as u32,
                index as u32 * copies,
                ran,
                SLOW,
            )
            .map(|_| index + 1)
        };
        ms.into_iter().enumerate().filter_map(see).collect()
    }
    /// The same for 60 pictures a second.
    fn told(ms: impl IntoIterator<Item = f64>) -> Vec<usize> {
        told_at(EVERY, 15, ms)
    }

    #[test]
    fn a_card_that_copies_far_too_slowly_is_told_once() {
        // Issue #370: 28 to 59 ms, here with a quick copy now and then.
        let reported = || {
            (0..500).map(|n| {
                if n % 5 == 4 {
                    0.3
                } else {
                    28. + (n % 30) as f64
                }
            })
        };
        // At 30 pictures a second, and at 60 and 120, of which such a card copies fewer.
        for copies in [8, 7, 5] {
            assert_eq!(told_at(EVERY, copies, reported()), [FIRST + WINDOW]);
        }
        // From one moment on: as soon as most of the last ones were slow.
        let later = (0..500).map(|n| if n < 100 { 0.3 } else { 14. });
        assert_eq!(told(later), [100 + MANY]);
        // A little above the limit it takes the pictures of a 60 fps stream, and harms nobody at 24.
        let above = || (0..500).map(|_| 9.);
        assert_eq!(told(above()), [FIRST + WINDOW]);
        assert!(told_at(EVERY, 6, above()).is_empty());
    }

    #[test]
    fn a_desktop_on_which_little_happens_is_no_slow_card() {
        // One picture a minute, a clock's, on a card that clocks its memory down between them.
        let minute = Duration::from_secs(60);
        assert!(told_at(minute, 1, (0..5000).map(|_| 10.)).is_empty());
        assert!(told_at(minute, 1, (0..5000).map(|_| 40.)).is_empty());
        // A text cursor, and a mouse moved now and then.
        assert!(told_at(Duration::from_millis(500), 1, (0..5000).map(|_| 40.)).is_empty());
        assert!(told_at(EVERY, 2, (0..5000).map(|_| 20.)).is_empty());
    }

    #[test]
    fn a_slow_moment_is_forgotten() {
        let mut slow = SlowCopies::default();
        let ran = Duration::from_millis(40);
        let start = Instant::now();
        let mut count = 0;
        // Three seconds of slow copies, again and again, with a still desktop between them.
        for round in 0..50 {
            for look in 0..12 {
                count += 6;
                let at = start + Duration::from_secs(30) * round + EVERY * look;
                assert_eq!(slow.see(at, count, ran, SLOW), None);
            }
        }
    }

    #[test]
    fn a_full_card_slow_first_copies_and_a_hang_are_no_slow_card() {
        let first = (0..500).map(|n| if n < FIRST { 800. } else { 0.4 });
        assert!(told(first).is_empty());
        let hang = (0..500).map(|n| if n == 200 { 2_000. } else { 0.4 });
        assert!(told(hang).is_empty());
        // A loading screen now and then, and a card at its limit.
        let loading = (0..500).map(|n| if n % 40 < 10 { 30. } else { 0.4 });
        assert!(told(loading).is_empty());
        assert!(told((0..500).map(|_| SLOW.as_secs_f64() * 1000.)).is_empty());
    }

    #[test]
    fn a_driver_that_starts_to_count_again_is_no_slow_card() {
        let mut slow = SlowCopies::default();
        let start = Instant::now();
        for look in 0..500u32 {
            let ran = Duration::from_millis(9);
            let count = 1000 - look;
            assert_eq!(slow.see(start + EVERY * look, count, ran, SLOW), None);
        }
    }

    /// Windows gave the display another swap chain, and with it a new queue, while the old one was
    /// close to being called slow.
    #[test]
    fn a_new_queue_is_judged_by_its_own_copies() {
        let mut slow = SlowCopies::default();
        let start = Instant::now();
        let old = (0..FIRST).map(|_| 0.4).chain((0..19).map(|n| {
            // One look short of the number that would do.
            if n < MANY - 1 { 28. } else { 0.4 }
        }));
        let looks = old
            .zip(1u32..)
            .map(|(ms, look)| (ms, 1_000 + look * 15))
            // The new one: its first copies are slow, as after every start.
            .chain((1..100).map(|look| (if look < 4 { 800. } else { 0.4 }, look * 15)));
        for (look, (ms, count)) in looks.enumerate() {
            let ran = Duration::from_secs_f64(ms / 1000.);
            let at = start + EVERY * look as u32;
            assert_eq!(slow.see(at, count, ran, SLOW), None, "look {look}");
        }
    }

    #[test]
    fn a_wait_is_told_from_a_slow_copy() {
        let refresh = Duration::from_micros(4167);
        let line = |p50_ms, ran_p50_ms| Summary {
            pictures: 100,
            p50_ms,
            p95_ms: 40.,
            max_ms: 40.,
            ran_p50_ms,
            ran_max_ms: 1.,
            unfinished: 0,
        };
        assert!(line(6., 0.2).waits(refresh));
        assert!(!line(4., 0.2).waits(refresh), "within one refresh");
        assert!(!line(6., 5.).waits(refresh), "the copy itself");
        assert!(!line(6., 0.).waits(refresh), "D3D11 doesn't say");
        let few = Summary {
            pictures: 3,
            ..line(6., 0.2)
        };
        assert!(!few.waits(refresh));
    }

    #[test]
    fn a_larger_picture_may_take_longer() {
        assert_eq!(slow(2560 * 1440 * 4, false), SLOW);
        assert_eq!(slow(3840 * 2160 * 8, false), SLOW);
        assert_eq!(slow(7680 * 4320 * 8, false), 4 * SLOW);
    }

    /// 9 ms for a 4K HDR picture: built-in graphics with one memory module, and no fault of D3D12.
    #[test]
    fn graphics_that_share_the_pcs_memory_may_take_longer() {
        let nine = Duration::from_millis(9);
        assert!(slow(3840 * 2160 * 8, false) < nine);
        assert!(slow(3840 * 2160 * 8, true) > 2 * nine);
        // What issue #370 measured is too slow for them as well.
        assert!(slow(3840 * 2160 * 8, true) < Duration::from_millis(28));
        assert_eq!(slow(7680 * 4320 * 8, true), 4 * slow(1920 * 1080 * 4, true));
    }

    #[test]
    fn a_copy_that_stays_the_newest_counts_once() {
        let mut slow = SlowCopies::default();
        let ran = Duration::from_millis(50);
        let start = Instant::now();
        // A desktop on which nothing moves.
        for look in 0..500 {
            assert_eq!(slow.see(start + EVERY * look, 7, ran, SLOW), None);
        }
    }
}
