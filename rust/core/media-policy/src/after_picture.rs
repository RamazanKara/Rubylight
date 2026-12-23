//! When the GPU gets a trivial query right after an encoded picture.
//!
//! With hardware-accelerated GPU scheduling on, Windows goes on counting the
//! 3D part of an NVIDIA GPU as busy after an NVENC picture until other work
//! reaches it. On a desktop that hardly changes the next work was the host's
//! own stall probe, up to 100 ms later, so Task Manager showed 50 to 95 % 3D
//! for an idle PC (#315). A query that does nothing, sent as soon as the
//! picture is out, ends that at once.
//!
//! A game or film in play gets no such query, since its next picture follows
//! soon anyway; only its first picture after a pause does.
//! All times are nanoseconds on one clock that never reads 0.
use std::time::Duration;

/// This many new pictures within [`WINDOW`] are a game's pace, or a film's.
const GAME_PICTURES: usize = 20;
const WINDOW: Duration = Duration::from_secs(1);
/// Two new pictures that went in closer together than this are one too: a game
/// or film that comes back from a pause is known by its second picture, not by
/// its twentieth. A film of 24 pictures a second reaches a 60 Hz display 33 and
/// 50 ms apart in turn.
const GAME_GAP: Duration = Duration::from_millis(60);
/// How long nothing may follow a picture before its query is sent.
const SETTLE: Duration = Duration::from_millis(2);
/// Windows can end a park this much late. `thread::sleep` has a timer of high
/// resolution and does not.
const COARSE_TICK: Duration = Duration::from_millis(16);

fn after(at: u64, wait: Duration) -> u64 {
    at.saturating_add(wait.as_nanos() as u64)
}

/// The pace of the new pictures, without repeats of a still one.
#[derive(Default)]
pub struct Pace {
    new: [u64; GAME_PICTURES],
    oldest: usize,
}
impl Pace {
    pub fn new_picture(&mut self, at: u64) {
        if self.new[0] == 0 {
            // Nothing is known in the first second: it counts as a game's.
            self.new = [at; GAME_PICTURES];
        }
        self.new[self.oldest] = at;
        self.oldest = (self.oldest + 1) % GAME_PICTURES;
    }
    /// Whether new pictures come slower than any game's. How long the last one
    /// took to encode does not count.
    pub fn quiet(&self, now: u64) -> bool {
        let first = self.new[self.oldest];
        let [last, previous] =
            [1, 2].map(|back| self.new[(self.oldest + GAME_PICTURES - back) % GAME_PICTURES]);
        first != 0
            && now >= after(first, WINDOW)
            && (last >= after(previous, GAME_GAP) || now >= after(last, GAME_GAP))
    }
}

/// What the thread that sends the queries does now.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    Query {
        after_picture: bool,
    },
    /// Wait; the next picture that is out may end it.
    Park(Duration),
    /// Wait to the end.
    Sleep(Duration),
}

/// What that thread knows: when its last query was sent and had finished, when
/// a picture last went into the encoder, and when one last came out while the
/// screen was [quiet](Pace::quiet).
#[derive(Clone, Copy, Debug, Default)]
pub struct Queries {
    pub sent: u64,
    pub finished: u64,
    pub submitted: u64,
    pub collected: u64,
}
impl Queries {
    /// A query is due `every` so often, and sooner after a picture that no
    /// query and no newer picture has followed.
    pub fn next(&self, now: u64, every: Duration) -> Next {
        let due = after(self.finished, every);
        if now >= due {
            return Next::Query {
                after_picture: false,
            };
        }
        if self.collected > self.sent && self.collected >= self.submitted {
            let settled = after(self.collected, SETTLE);
            if now >= settled {
                return Next::Query {
                    after_picture: true,
                };
            }
            return Next::Sleep(Duration::from_nanos(settled.min(due) - now));
        }
        let left = Duration::from_nanos(due - now);
        match left.checked_sub(COARSE_TICK) {
            Some(park) if !park.is_zero() => Next::Park(park),
            _ => Next::Sleep(left),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const MS: u64 = 1_000_000;
    const EVERY: Duration = Duration::from_millis(100);

    /// Whether each of `new` pictures, `gap` ms apart and out 5 ms after it
    /// went in, finds the screen quiet.
    fn quiet_after(pace: &mut Pace, from: u64, gap: u64, new: u64) -> Vec<bool> {
        (0..new)
            .map(|picture| {
                let at = from + picture * gap * MS;
                pace.new_picture(at);
                pace.quiet(at + 5 * MS)
            })
            .collect()
    }

    #[test]
    fn a_ticking_desktop_is_quiet_and_a_game_never_is() {
        // Nine changes a second, as on the reporter's desktop (#315).
        let quiet = quiet_after(&mut Pace::default(), MS, 109, 40);
        assert!(!quiet[..9].contains(&true), "nothing is known yet");
        assert!(!quiet[10..].contains(&false));
        // 24, 30, 60 and 240 pictures a second.
        for gap in [41, 33, 16, 4] {
            let quiet = quiet_after(&mut Pace::default(), MS, gap, 600);
            assert!(!quiet.contains(&true), "{gap} ms");
        }
        assert!(!Pace::default().quiet(5000 * MS), "no picture yet");
    }

    #[test]
    fn one_long_frame_does_not_make_a_game_quiet() {
        let mut pace = Pace::default();
        quiet_after(&mut pace, MS, 16, 120);
        // 300 ms of loading, then it goes on.
        let quiet = quiet_after(&mut pace, (120 * 16 + 300) * MS, 16, 60);
        assert!(!quiet.contains(&true));
    }

    #[test]
    fn a_game_after_a_still_screen_is_known_by_its_second_picture() {
        let mut pace = Pace::default();
        quiet_after(&mut pace, MS, 109, 40);
        let quiet = quiet_after(&mut pace, 60_000 * MS, 16, 60);
        assert!(!quiet[1..].contains(&true));
    }

    /// Pictures `gaps` ms apart in turn, each out `encode` ms after it went in,
    /// for three seconds after a pause of `pause` ms: how many find the screen quiet.
    fn quiet_after_a_pause(before: &[u64], pause: u64, gaps: &[u64], encode: u64) -> usize {
        let mut pace = Pace::default();
        let mut at = MS;
        for gap in before.iter().cycle().take(120) {
            pace.new_picture(at);
            at += gap * MS;
        }
        at += pause * MS;
        let end = at + 3000 * MS;
        let mut quiet = 0;
        for gap in gaps.iter().cycle() {
            if at >= end {
                return quiet;
            }
            pace.new_picture(at);
            quiet += usize::from(pace.quiet(at + encode * MS));
            at += gap * MS;
        }
        quiet
    }

    #[test]
    fn a_film_of_24_on_60_hz_is_known_by_its_second_picture() {
        // After a still desktop, and after a stop in play.
        for encode in [3, 9, 18] {
            assert_eq!(quiet_after_a_pause(&[109], 5000, &[33, 50], encode), 1);
            assert_eq!(quiet_after_a_pause(&[109], 5000, &[50, 33], encode), 1);
            assert_eq!(quiet_after_a_pause(&[33, 50], 300, &[33, 50], encode), 1);
        }
    }

    #[test]
    fn a_long_encode_time_does_not_make_a_game_or_film_quiet() {
        for (gap, encode) in [(33, 18), (33, 30), (41, 9), (41, 18), (16, 15)] {
            assert_eq!(quiet_after_a_pause(&[109], 5000, &[gap], encode), 1);
            assert_eq!(quiet_after_a_pause(&[gap], 900, &[gap], encode), 1);
        }
    }

    #[test]
    fn repeats_of_a_still_picture_are_quiet_again_a_second_after_the_game() {
        let mut pace = Pace::default();
        quiet_after(&mut pace, MS, 16, 120);
        let last = MS + 119 * 16 * MS;
        assert!(!pace.quiet(last + 500 * MS));
        assert!(pace.quiet(last + 1001 * MS));
    }

    #[test]
    fn a_picture_nothing_follows_gets_its_query_at_once_and_only_one() {
        let mut queries = Queries {
            sent: 1000 * MS,
            finished: 1001 * MS,
            submitted: 1010 * MS,
            collected: 1015 * MS,
        };
        assert_eq!(
            queries.next(1015 * MS, EVERY),
            Next::Sleep(Duration::from_millis(2))
        );
        assert_eq!(
            queries.next(1017 * MS, EVERY),
            Next::Query {
                after_picture: true
            }
        );
        queries.sent = 1017 * MS;
        queries.finished = 1018 * MS;
        assert_eq!(
            queries.next(1018 * MS, EVERY),
            Next::Park(Duration::from_millis(84))
        );
    }

    #[test]
    fn a_picture_with_a_newer_one_behind_it_gets_none() {
        let queries = Queries {
            sent: 1000 * MS,
            finished: 1001 * MS,
            submitted: 1016 * MS,
            collected: 1015 * MS,
        };
        assert_eq!(
            queries.next(1017 * MS, EVERY),
            Next::Park(Duration::from_millis(68))
        );
    }

    #[test]
    fn a_picture_that_comes_out_during_a_query_gets_its_own() {
        let queries = Queries {
            sent: 1000 * MS,
            finished: 1004 * MS,
            submitted: 995 * MS,
            collected: 1001 * MS,
        };
        assert_eq!(
            queries.next(1004 * MS, EVERY),
            Next::Query {
                after_picture: true
            }
        );
    }

    #[test]
    fn the_stall_check_stays_due_every_100_ms() {
        // A game: pictures go in, and none is reported as out.
        let mut queries = Queries {
            sent: 1000 * MS,
            finished: 1001 * MS,
            ..Queries::default()
        };
        queries.submitted = 1090 * MS;
        // The last stretch is slept, so a coarse timer cannot delay it.
        assert_eq!(
            queries.next(1001 * MS, EVERY),
            Next::Park(Duration::from_millis(84))
        );
        assert_eq!(
            queries.next(1085 * MS, EVERY),
            Next::Sleep(Duration::from_millis(16))
        );
        let regular = Next::Query {
            after_picture: false,
        };
        assert_eq!(queries.next(1101 * MS, EVERY), regular);
        // Not even a picture that has just come out holds it back.
        queries.collected = 1100 * MS;
        assert_eq!(
            queries.next(1100 * MS, EVERY),
            Next::Sleep(Duration::from_millis(1))
        );
        assert_eq!(queries.next(1101 * MS, EVERY), regular);
    }
}
