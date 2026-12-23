//! How long a virtual display's pictures need from Windows' hands into the host's textures,
//! sampled for the log.
//!
//! What the D3D12 copy queue ([`crate::display_swap_chain`]) costs or gains differs from card to
//! card. The log, and with it a problem report, says which one a display used and how long its
//! copies took, so a report about a slow card can be told from any other slow stream.

use std::time::Duration;

/// One picture is timed this often, which is enough for the log and nothing for the card.
pub const EVERY: Duration = Duration::from_millis(250);
/// How long a copy is waited for.
pub const LONGEST: Duration = Duration::from_millis(250);
/// How often the log hears about it, besides the end of the capture.
pub const REPORT: Duration = Duration::from_secs(30);

/// The pictures timed since the last line in the log.
#[derive(Debug, Default)]
pub struct CopyTimes {
    took: Vec<Duration>,
    unfinished: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Summary {
    pub pictures: usize,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub max_ms: f64,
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

    /// What the log says about the pictures since the last call; `None` without any.
    pub fn take(&mut self) -> Option<Summary> {
        let Self {
            mut took,
            unfinished,
        } = std::mem::take(self);
        if took.is_empty() && unfinished == 0 {
            return None;
        }
        took.sort_unstable();
        let at = |percent: usize| {
            let rank = (took.len() * percent).div_ceil(100).max(1);
            took.get(rank - 1)
                .map_or(0., |took| (took.as_secs_f64() * 1e5).round() / 100.)
        };
        Some(Summary {
            pictures: took.len(),
            p50_ms: at(50),
            p95_ms: at(95),
            max_ms: at(100),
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
        assert_eq!(
            times.take(),
            Some(Summary {
                pictures: 100,
                p50_ms: 0.5,
                p95_ms: 0.95,
                max_ms: 40.13,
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
}
