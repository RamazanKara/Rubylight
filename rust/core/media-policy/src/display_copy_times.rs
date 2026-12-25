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

use std::{collections::VecDeque, time::Duration};

/// One picture is timed this often, which is enough for the log and nothing for the card.
pub const EVERY: Duration = Duration::from_millis(250);
/// How long a copy is waited for.
pub const LONGEST: Duration = Duration::from_millis(250);
/// How often the log hears about it, besides the end of the capture.
pub const REPORT: Duration = Duration::from_secs(30);

/// A copy that keeps the card itself busy for longer than this is far too slow, up to a 4K HDR
/// picture ([`slow`]). Graphics built into a processor need about 2 ms for one.
const SLOW: Duration = Duration::from_millis(8);
const UP_TO_BYTES: u64 = 3840 * 2160 * 8;
/// The same for a picture of `bytes`. A larger one gets as much more time as it is larger: 8K HDR on
/// graphics built into a processor is slow, and D3D11 would copy it no faster.
pub fn slow(bytes: u64) -> Duration {
    SLOW.mul_f64((bytes as f64 / UP_TO_BYTES as f64).max(1.))
}

/// The first copies of a display can take most of a second on a card that copies normally afterwards.
const FIRST: usize = 8;
/// So many copies are looked at together, one each [`EVERY`] at most: five seconds.
const WINDOW: usize = 20;
/// So many of them have to be slow. One that hangs, or a few in a loading screen, say nothing.
const MANY: usize = 15;

/// Notices a card that copies far too slowly, by the time it worked on the copies alone.
#[derive(Debug, Default)]
pub struct SlowCopies {
    /// The number of the copy looked at last.
    last: Option<u32>,
    seen: usize,
    window: VecDeque<Duration>,
    said: bool,
}
impl SlowCopies {
    /// The driver's newest finished copy is number `count`, and the card worked on it for `ran`, where
    /// more than `limit` is too slow. Says once that this card is, with the middle of its last copies.
    pub fn see(&mut self, count: u32, ran: Duration, limit: Duration) -> Option<Duration> {
        if self.said || self.last.replace(count) == Some(count) {
            return None;
        }
        self.seen += 1;
        if self.seen <= FIRST {
            return None;
        }
        if self.window.len() == WINDOW {
            self.window.pop_front();
        }
        self.window.push_back(ran);
        let slow = self.window.iter().filter(|ran| **ran > limit).count();
        if self.window.len() < WINDOW || slow < MANY {
            return None;
        }
        self.said = true;
        let mut all: Vec<_> = self.window.drain(..).collect();
        all.sort_unstable();
        all.get(WINDOW / 2).copied()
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

    /// When, by the copy's number, a card with these times is told to be too slow.
    fn told(millis: impl IntoIterator<Item = f64>) -> Vec<usize> {
        let mut slow = SlowCopies::default();
        let see = |(index, ms): (usize, f64)| {
            let ran = Duration::from_secs_f64(ms / 1000.);
            slow.see(index as u32, ran, SLOW).map(|_| index + 1)
        };
        millis.into_iter().enumerate().filter_map(see).collect()
    }

    #[test]
    fn a_card_that_copies_far_too_slowly_is_told_once() {
        // Issue #370: 28 to 59 ms, here with a quick copy now and then.
        let reported = (0..500).map(|n| {
            if n % 5 == 4 {
                0.3
            } else {
                28. + (n % 30) as f64
            }
        });
        assert_eq!(told(reported), [FIRST + WINDOW]);
        // From one moment on: as soon as most of the last ones were slow.
        let later = (0..500).map(|n| if n < 100 { 0.3 } else { 14. });
        assert_eq!(told(later), [100 + MANY]);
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
    fn a_larger_picture_may_take_longer() {
        assert_eq!(slow(2560 * 1440 * 4), SLOW);
        assert_eq!(slow(3840 * 2160 * 8), SLOW);
        assert_eq!(slow(7680 * 4320 * 8), 4 * SLOW);
    }

    #[test]
    fn a_copy_that_stays_the_newest_counts_once() {
        let mut slow = SlowCopies::default();
        // A desktop on which nothing moves.
        for _ in 0..500 {
            assert_eq!(slow.see(7, Duration::from_millis(50), SLOW), None);
        }
    }
}
